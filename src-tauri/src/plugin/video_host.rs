use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager, WebviewWindow};

use super::{
    auxiliary_window::AuxiliaryWindowRuntime,
    commands::PluginRuntime,
    video_stream::{PreviewStreamHandle, VerifiedPreviewStream},
    video_webview::{
        VideoWebviewRuntime, WebviewError, WebviewExtractRequest, WebviewExtractResult,
        WebviewSessionOpenRequest, WebviewSessionOpenResult,
    },
};

pub const VIDEO_EXTRACT_PERMISSION: &str = "host.video.extract";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoHostError {
    pub code: String,
    pub message: String,
}

impl VideoHostError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

pub(super) fn resolve_download_dir(app: &AppHandle) -> Result<PathBuf, VideoHostError> {
    app.path().download_dir().map_err(|error| {
        VideoHostError::new(
            "DOWNLOAD_DIR_UNAVAILABLE",
            format!("无法定位系统下载目录：{error}"),
        )
    })
}

pub(super) fn prepare_download_params(
    params: Value,
    download_dir: &Path,
) -> Result<Value, VideoHostError> {
    let mut object = match params {
        Value::Object(map) => map,
        _ => {
            return Err(VideoHostError::new(
                "NATIVE_SERVICE_INVALID_PARAMS",
                "video.media.download 参数必须是对象",
            ))
        }
    };
    if object.contains_key("directory") {
        return Err(VideoHostError::new(
            "NATIVE_SERVICE_INVALID_PARAMS",
            "插件不允许自定义下载目录",
        ));
    }
    let Some(items) = object.get("items").and_then(Value::as_array) else {
        return Err(VideoHostError::new(
            "NATIVE_SERVICE_INVALID_PARAMS",
            "video.media.download 缺少 items 列表",
        ));
    };
    if items.is_empty() || items.len() > 100 {
        return Err(VideoHostError::new(
            "NATIVE_SERVICE_INVALID_PARAMS",
            "下载列表为空或超出数量上限",
        ));
    }
    if !download_dir.is_absolute() {
        return Err(VideoHostError::new(
            "DOWNLOAD_DIR_UNAVAILABLE",
            "系统下载目录路径无效",
        ));
    }
    object.insert(
        "directory".to_string(),
        json!(download_dir.to_string_lossy().into_owned()),
    );
    Ok(Value::Object(object))
}

pub(super) fn is_allowed_media_extension(ext: &str) -> bool {
    matches!(
        ext.trim().to_ascii_lowercase().as_str(),
        "mp4"
            | "webm"
            | "m4a"
            | "m4s"
            | "mp3"
            | "jpg"
            | "jpeg"
            | "png"
            | "webp"
            | "gif"
            | "vtt"
            | "srt"
    )
}

#[derive(Debug)]
struct ResolvedDownloadTarget {
    path: PathBuf,
    is_root_dir: bool,
}

fn resolve_downloaded_target(
    download_dir: &Path,
    raw_path: &str,
    require_file: bool,
) -> Result<ResolvedDownloadTarget, VideoHostError> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err(VideoHostError::new("DOWNLOAD_INVALID_PATH", "文件路径为空"));
    }
    let canonical_dir = std::fs::canonicalize(download_dir).map_err(|error| {
        VideoHostError::new(
            "DOWNLOAD_DIR_UNAVAILABLE",
            format!("无法访问下载目录：{error}"),
        )
    })?;
    let canonical_target = std::fs::canonicalize(trimmed)
        .map_err(|_| VideoHostError::new("DOWNLOAD_FILE_NOT_FOUND", "文件不存在或已被移动"))?;
    if !canonical_target.starts_with(&canonical_dir) {
        return Err(VideoHostError::new(
            "DOWNLOAD_PATH_OUTSIDE_DIR",
            "仅允许打开下载目录内的文件",
        ));
    }
    let is_root_dir = canonical_target == canonical_dir;
    if require_file {
        if !canonical_target.is_file() {
            return Err(VideoHostError::new(
                "DOWNLOAD_NOT_A_FILE",
                "目标路径不是可打开的文件",
            ));
        }
        let ext = canonical_target
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or_default();
        if !is_allowed_media_extension(ext) {
            return Err(VideoHostError::new(
                "DOWNLOAD_DISALLOWED_FILE_TYPE",
                "仅允许直接打开媒体或字幕文件",
            ));
        }
    } else if canonical_target.is_dir() && !is_root_dir {
        return Err(VideoHostError::new(
            "DOWNLOAD_INVALID_PATH",
            "仅允许定位下载目录本身或目录内的单个文件",
        ));
    }
    Ok(ResolvedDownloadTarget {
        path: canonical_target,
        is_root_dir,
    })
}

fn strip_windows_verbatim_prefix(raw: &str) -> String {
    if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(stripped) = raw.strip_prefix(r"\\?\") {
        stripped.to_string()
    } else {
        raw.to_string()
    }
}

fn local_open_command(
    target_os: &str,
    target: &Path,
    reveal: bool,
    is_root_dir: bool,
) -> Result<(String, Vec<String>), VideoHostError> {
    let target_str = target.to_string_lossy().into_owned();
    match (target_os, reveal) {
        ("macos", false) => Ok(("open".into(), vec![target_str])),
        ("macos", true) => {
            if is_root_dir {
                Ok(("open".into(), vec![target_str]))
            } else {
                Ok(("open".into(), vec!["-R".into(), target_str]))
            }
        }
        ("windows", false) => {
            let win_target = strip_windows_verbatim_prefix(&target_str);
            Ok(("explorer.exe".into(), vec![win_target]))
        }
        ("windows", true) => {
            let win_target = strip_windows_verbatim_prefix(&target_str);
            if is_root_dir {
                Ok(("explorer.exe".into(), vec![win_target]))
            } else {
                Ok(("explorer.exe".into(), vec![format!("/select,{win_target}")]))
            }
        }
        ("linux", false) => Ok(("xdg-open".into(), vec![target_str])),
        ("linux", true) => {
            let folder = if is_root_dir {
                target
            } else {
                target.parent().unwrap_or(target)
            };
            Ok(("xdg-open".into(), vec![folder.to_string_lossy().into_owned()]))
        }
        _ => Err(VideoHostError::new(
            "DOWNLOAD_OPEN_UNSUPPORTED",
            "当前系统不支持此打开操作",
        )),
    }
}

fn authorize_video_frame_call(
    runtime: &PluginRuntime,
    auxiliary: &AuxiliaryWindowRuntime,
    window: &WebviewWindow,
    app_id: &str,
    session_id: &str,
) -> Result<(), VideoHostError> {
    auxiliary
        .authorize_frame_app(session_id, window.label(), app_id)
        .map_err(|_| {
            VideoHostError::new("HOST_PERMISSION_DENIED", "视频宿主会话校验失败")
        })?;
    runtime
        .authorize_permission(app_id, VIDEO_EXTRACT_PERMISSION)
        .map_err(|error| VideoHostError::new(error.code, error.message))
}

pub(super) async fn open_downloaded_file(
    app: &AppHandle,
    runtime: &PluginRuntime,
    auxiliary: &AuxiliaryWindowRuntime,
    window: &WebviewWindow,
    app_id: &str,
    session_id: &str,
    path: &str,
) -> Result<(), VideoHostError> {
    authorize_video_frame_call(runtime, auxiliary, window, app_id, session_id)?;
    let download_dir = resolve_download_dir(app)?;
    let target = resolve_downloaded_target(&download_dir, path, true)?;
    let (program, args) =
        local_open_command(std::env::consts::OS, &target.path, false, target.is_root_dir)?;
    std::process::Command::new(program)
        .args(args)
        .spawn()
        .map(|_| ())
        .map_err(|error| VideoHostError::new("DOWNLOAD_OPEN_FAILED", format!("打开文件失败：{error}")))
}

pub(super) async fn reveal_downloaded_file(
    app: &AppHandle,
    runtime: &PluginRuntime,
    auxiliary: &AuxiliaryWindowRuntime,
    window: &WebviewWindow,
    app_id: &str,
    session_id: &str,
    path: &str,
) -> Result<(), VideoHostError> {
    authorize_video_frame_call(runtime, auxiliary, window, app_id, session_id)?;
    let download_dir = resolve_download_dir(app)?;
    let target = resolve_downloaded_target(&download_dir, path, false)?;
    let (program, args) =
        local_open_command(std::env::consts::OS, &target.path, true, target.is_root_dir)?;
    std::process::Command::new(program)
        .args(args)
        .spawn()
        .map(|_| ())
        .map_err(|error| {
            VideoHostError::new(
                "DOWNLOAD_REVEAL_FAILED",
                format!("打开文件管理器失败：{error}"),
            )
        })
}

pub(super) async fn create_preview_stream(
    runtime: &PluginRuntime,
    auxiliary: &AuxiliaryWindowRuntime,
    window: &WebviewWindow,
    app_id: &str,
    session_id: &str,
    url: &str,
    platform: Option<String>,
) -> Result<PreviewStreamHandle, VideoHostError> {
    authorize_video_frame_call(runtime, auxiliary, window, app_id, session_id)?;
    let verified = VerifiedPreviewStream::validate(url, platform)
        .map_err(|error| VideoHostError::new(error.code, error.message))?;
    runtime
        .register_frame_stream(session_id, app_id, verified)
        .map_err(|error| VideoHostError::new(error.code, error.message))
}

pub(super) async fn release_preview_stream(
    runtime: &PluginRuntime,
    auxiliary: &AuxiliaryWindowRuntime,
    window: &WebviewWindow,
    app_id: &str,
    session_id: &str,
    stream_id: &str,
) -> Result<(), VideoHostError> {
    authorize_video_frame_call(runtime, auxiliary, window, app_id, session_id)?;
    runtime
        .release_frame_stream(session_id, app_id, stream_id)
        .map_err(|error| VideoHostError::new(error.code, error.message))
}

fn map_webview_error(error: WebviewError) -> VideoHostError {
    VideoHostError::new(error.code, error.message)
}

fn reauthorize_webview_call(
    runtime: &PluginRuntime,
    auxiliary: &AuxiliaryWindowRuntime,
    window: &WebviewWindow,
    app_id: &str,
    session_id: &str,
) -> Result<(), WebviewError> {
    authorize_video_frame_call(runtime, auxiliary, window, app_id, session_id)
        .map_err(|error| WebviewError::new(error.code, error.message))
}

pub(super) async fn webview_open_session(
    app: &AppHandle,
    runtime: &PluginRuntime,
    auxiliary: &AuxiliaryWindowRuntime,
    webview_runtime: &VideoWebviewRuntime,
    window: &WebviewWindow,
    app_id: &str,
    session_id: &str,
    request: WebviewSessionOpenRequest,
) -> Result<WebviewSessionOpenResult, VideoHostError> {
    authorize_video_frame_call(runtime, auxiliary, window, app_id, session_id)?;
    webview_runtime
        .open_session(app, app_id, session_id, request, || {
            reauthorize_webview_call(runtime, auxiliary, window, app_id, session_id)
        })
        .await
        .map_err(map_webview_error)
}

pub(super) async fn webview_extract_media(
    app: &AppHandle,
    runtime: &PluginRuntime,
    auxiliary: &AuxiliaryWindowRuntime,
    webview_runtime: &VideoWebviewRuntime,
    window: &WebviewWindow,
    app_id: &str,
    session_id: &str,
    request: WebviewExtractRequest,
) -> Result<WebviewExtractResult, VideoHostError> {
    authorize_video_frame_call(runtime, auxiliary, window, app_id, session_id)?;
    webview_runtime
        .extract_media(app, app_id, session_id, request, || {
            reauthorize_webview_call(runtime, auxiliary, window, app_id, session_id)
        })
        .await
        .map_err(map_webview_error)
}

pub(super) async fn webview_clear_session(
    app: &AppHandle,
    runtime: &PluginRuntime,
    auxiliary: &AuxiliaryWindowRuntime,
    webview_runtime: &VideoWebviewRuntime,
    window: &WebviewWindow,
    app_id: &str,
    session_id: &str,
    partition: &str,
) -> Result<(), VideoHostError> {
    authorize_video_frame_call(runtime, auxiliary, window, app_id, session_id)?;
    webview_runtime
        .clear_session(app, app_id, partition, || {
            reauthorize_webview_call(runtime, auxiliary, window, app_id, session_id)
        })
        .await
        .map_err(map_webview_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn prepare_download_params_rejects_client_directory_and_injects_host_downloads() {
        let dir = std::env::temp_dir();
        let injected = prepare_download_params(
            json!({
                "items": [{ "url": "https://v95-aw-web.douyinvod.com/clip.mp4", "platform": "douyin" }]
            }),
            &dir,
        )
        .unwrap();
        assert_eq!(
            injected.get("directory").and_then(Value::as_str),
            Some(dir.to_string_lossy().as_ref())
        );

        let err = prepare_download_params(
            json!({
                "directory": "/tmp/evil",
                "items": [{ "url": "https://v95-aw-web.douyinvod.com/clip.mp4" }]
            }),
            &dir,
        )
        .unwrap_err();
        assert_eq!(err.code, "NATIVE_SERVICE_INVALID_PARAMS");

        let empty_err = prepare_download_params(json!({ "items": [] }), &dir).unwrap_err();
        assert_eq!(empty_err.code, "NATIVE_SERVICE_INVALID_PARAMS");
    }

    #[test]
    fn resolve_downloaded_target_enforces_downloads_boundary_and_media_extensions() {
        let root = std::env::temp_dir().join(format!(
            "attool-video-open-test-{}",
            uuid::Uuid::new_v4()
        ));
        let downloads = root.join("Downloads");
        let outside = root.join("outside.mp4");
        fs::create_dir_all(&downloads).unwrap();
        let media = downloads.join("clip.mp4");
        let script = downloads.join("evil.sh");
        let app_bundle = downloads.join("Trojan.app");
        fs::write(&media, b"video").unwrap();
        fs::write(&script, b"#!/bin/sh").unwrap();
        fs::create_dir_all(&app_bundle).unwrap();
        fs::write(&outside, b"secret").unwrap();

        let resolved_media = resolve_downloaded_target(&downloads, media.to_str().unwrap(), true).unwrap();
        assert_eq!(resolved_media.path, fs::canonicalize(&media).unwrap());
        assert!(!resolved_media.is_root_dir);
        assert_eq!(
            resolve_downloaded_target(&downloads, script.to_str().unwrap(), true)
                .unwrap_err()
                .code,
            "DOWNLOAD_DISALLOWED_FILE_TYPE"
        );
        assert_eq!(
            resolve_downloaded_target(&downloads, app_bundle.to_str().unwrap(), false)
                .unwrap_err()
                .code,
            "DOWNLOAD_INVALID_PATH"
        );
        assert_eq!(
            resolve_downloaded_target(&downloads, script.to_str().unwrap(), false)
                .unwrap()
                .path,
            fs::canonicalize(&script).unwrap()
        );
        let resolved_root =
            resolve_downloaded_target(&downloads, downloads.to_str().unwrap(), false).unwrap();
        assert_eq!(resolved_root.path, fs::canonicalize(&downloads).unwrap());
        assert!(resolved_root.is_root_dir);
        assert_eq!(
            resolve_downloaded_target(&downloads, outside.to_str().unwrap(), true)
                .unwrap_err()
                .code,
            "DOWNLOAD_PATH_OUTSIDE_DIR"
        );
        let traversal = downloads.join("..").join("outside.mp4");
        assert_eq!(
            resolve_downloaded_target(&downloads, traversal.to_str().unwrap(), true)
                .unwrap_err()
                .code,
            "DOWNLOAD_PATH_OUTSIDE_DIR"
        );

        #[cfg(unix)]
        {
            let link = downloads.join("escape.mp4");
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            assert_eq!(
                resolve_downloaded_target(&downloads, link.to_str().unwrap(), true)
                    .unwrap_err()
                    .code,
                "DOWNLOAD_PATH_OUTSIDE_DIR"
            );
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn builds_platform_open_commands_and_strips_windows_verbatim_prefixes() {
        assert_eq!(
            strip_windows_verbatim_prefix(r"\\?\C:\Users\Alice\Downloads\demo.mp4"),
            r"C:\Users\Alice\Downloads\demo.mp4"
        );
        assert_eq!(
            strip_windows_verbatim_prefix(r"\\?\UNC\server\share\demo.mp4"),
            r"\\server\share\demo.mp4"
        );
        assert_eq!(
            local_open_command(
                "windows",
                Path::new(r"\\?\C:\Users\Alice\Downloads\demo.mp4"),
                true,
                false
            )
            .unwrap(),
            (
                "explorer.exe".into(),
                vec![r"/select,C:\Users\Alice\Downloads\demo.mp4".into()]
            )
        );
        assert_eq!(
            local_open_command("macos", Path::new("/tmp/demo.mp4"), true, false).unwrap(),
            ("open".into(), vec!["-R".into(), "/tmp/demo.mp4".into()])
        );
        assert_eq!(
            local_open_command("macos", Path::new("/tmp/Downloads"), true, true).unwrap(),
            ("open".into(), vec!["/tmp/Downloads".into()])
        );
        assert_eq!(
            local_open_command("linux", Path::new("/tmp/demo.mp4"), true, false).unwrap(),
            ("xdg-open".into(), vec!["/tmp".into()])
        );
    }
}
