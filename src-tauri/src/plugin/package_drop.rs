use super::*;
use std::io::Write;
use tauri::ipc::{InvokeBody, Request};
use tempfile::NamedTempFile;

pub(super) struct Upload {
    id: String,
    file: NamedTempFile,
    written: u64,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DropPreview {
    Official {
        ticket: String,
        package: InspectedPackage,
    },
    Development {
        preview: DevelopmentPreview,
    },
}

fn invalid() -> PluginCommandError {
    PluginCommandError::new("PACKAGE_DROP_INVALID", "应用包传输中断，请重新拖入文件")
}

impl PluginRuntime {
    pub(super) fn append_drop(
        &self,
        id: &str,
        offset: u64,
        bytes: &[u8],
    ) -> Result<(), PluginCommandError> {
        if bytes.is_empty() || bytes.len() > 2 * 1024 * 1024 || Uuid::parse_str(id).is_err() {
            return Err(invalid());
        }
        let mut pending = self.package_drop.lock().map_err(|_| invalid())?;
        if offset == 0 {
            *pending = Some(Upload {
                id: id.to_owned(),
                file: NamedTempFile::new().map_err(|_| invalid())?,
                written: 0,
            });
        }
        let upload = pending
            .as_mut()
            .filter(|u| u.id == id && u.written == offset)
            .ok_or_else(invalid)?;
        if upload.written + bytes.len() as u64 > 256 * 1024 * 1024 {
            return Err(PluginCommandError::new(
                "PACKAGE_DROP_TOO_LARGE",
                "拖入的应用包不能超过 256 MiB",
            ));
        }
        upload.file.write_all(bytes).map_err(|_| invalid())?;
        upload.written += bytes.len() as u64;
        Ok(())
    }

    pub(super) fn take_drop(
        &self,
        id: &str,
        size: u64,
    ) -> Result<(NamedTempFile, bool), PluginCommandError> {
        let upload = self
            .package_drop
            .lock()
            .map_err(|_| invalid())?
            .take_if(|u| u.id == id)
            .filter(|u| u.written == size)
            .ok_or_else(invalid)?;
        let key = crate::plugin::package::declared_publisher_key(upload.file.path())?;
        Ok((upload.file, self.development_keys.contains_key(&key)))
    }
}

#[tauri::command]
pub fn plugin_package_drop_chunk(
    request: Request<'_>,
    window: tauri::WebviewWindow,
    runtime: State<'_, PluginRuntime>,
) -> Result<(), PluginCommandError> {
    developer_commands::main_window(&window)?;
    let header = |name: &str| {
        request
            .headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(invalid)
    };
    let InvokeBody::Raw(bytes) = request.body() else {
        return Err(invalid());
    };
    runtime.append_drop(
        header("x-drop-id")?,
        header("x-drop-offset")?.parse().map_err(|_| invalid())?,
        bytes,
    )
}

#[tauri::command]
pub async fn plugin_preview_package_drop(
    id: String,
    size: u64,
    window: tauri::WebviewWindow,
    runtime: State<'_, PluginRuntime>,
    catalog: State<'_, CatalogRuntime>,
) -> Result<DropPreview, PluginCommandError> {
    developer_commands::main_window(&window)?;
    let worker = runtime.inner().clone();
    let ticket = id.clone();
    let (file, development) =
        tauri::async_runtime::spawn_blocking(move || worker.take_drop(&id, size))
            .await
            .map_err(join_error)??;
    if development {
        if !runtime.development_store()?.developer_mode()? {
            return Err(PluginCommandError::new(
                "DEVELOPMENT_UNAVAILABLE",
                "这是开发包，请先在设置中开启开发者模式",
            ));
        }
        let path = file.path().to_str().ok_or_else(invalid)?.to_owned();
        let preview = plugin_preview_development(path, window, runtime).await?;
        Ok(DropPreview::Development { preview })
    } else {
        let package = inspect_local_package(ticket.clone(), Some(file), &runtime, &catalog).await?;
        Ok(DropPreview::Official { ticket, package })
    }
}

#[tauri::command]
pub fn plugin_cancel_package_drop(
    id: String,
    window: tauri::WebviewWindow,
    runtime: State<'_, PluginRuntime>,
) -> Result<(), PluginCommandError> {
    developer_commands::main_window(&window)?;
    runtime
        .package_drop
        .lock()
        .map_err(|_| invalid())?
        .take_if(|u| u.id == id);
    runtime
        .local_preview
        .lock()
        .map_err(|_| invalid())?
        .take_if(|p| p.path == id);
    Ok(())
}
