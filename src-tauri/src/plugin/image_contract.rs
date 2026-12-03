use serde_json::Value;
type Check = fn(&Value) -> bool;
fn exact(value: &Value, fields: &[(&str, Check)]) -> bool {
    value.as_object().is_some_and(|object| {
        object.len() == fields.len()
            && fields
                .iter()
                .all(|(key, check)| object.get(*key).is_some_and(check))
    })
}
fn bounded_text(value: &Value, max: usize) -> bool {
    value.as_str().is_some_and(|s| {
        !s.is_empty() && s.chars().count() <= max && !s.chars().any(char::is_control)
    })
}
fn token(value: &Value) -> bool {
    bounded_text(value, 256)
}
fn id(value: &Value) -> bool {
    bounded_text(value, 128)
        && value
            .as_str()
            .unwrap()
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}
fn number(value: &Value, min: u64, max: u64) -> bool {
    value.as_u64().is_some_and(|n| (min..=max).contains(&n))
}
fn boolean(value: &Value) -> bool {
    value.is_boolean()
}
fn resolution(value: &Value) -> bool {
    matches!(value.as_str(), Some("original" | "1080" | "720"))
}
fn rate(value: &Value) -> bool {
    number(value, 1, 120)
}
fn extension(value: &Value) -> bool {
    matches!(value.as_str(), Some("mp4" | "webm"))
}
fn options(value: &Value) -> bool {
    exact(
        value,
        &[
            ("resolution", resolution),
            ("frameRate", rate),
            ("systemAudio", boolean),
            ("microphone", boolean),
        ],
    )
}
fn region(value: &Value) -> bool {
    exact(
        value,
        &[
            ("x", |v| number(v, 0, u32::MAX.into())),
            ("y", |v| number(v, 0, u32::MAX.into())),
            ("width", |v| number(v, 1, 32768)),
            ("height", |v| number(v, 1, 32768)),
        ],
    ) && value["width"].as_u64().unwrap() * value["height"].as_u64().unwrap() <= 100_000_000
}
fn batch(value: &Value) -> bool {
    value.as_array().is_some_and(|a| {
        !a.is_empty()
            && a.len() <= 64
            && a.iter().all(token)
            && a.iter().enumerate().all(|(i, v)| !a[..i].contains(v))
    })
}
fn chunk(value: &Value) -> bool {
    value.as_str().is_some_and(|s| {
        !s.is_empty() && s.len() <= 1_398_104 && s.len() % 4 == 0 && {
            let data = s.trim_end_matches('=');
            s.len() - data.len() <= 2
                && (s.len() / 4 * 3 - (s.len() - data.len())) <= 1024 * 1024
                && data
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/'))
        }
    })
}
fn hash(value: &Value) -> bool {
    value.as_str().is_some_and(|s| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}
pub(super) fn valid_params(method: &str, params: &Value) -> bool {
    if serde_json::to_vec(params).map_or(true, |b| b.len() + method.len() > 2 * 1024 * 1024) {
        return false;
    }
    match method {
        "image.compress" => exact(
            params,
            &[
                ("inputTokens", batch),
                ("outputToken", token),
                ("quality", |v| number(v, 1, 100)),
            ],
        ),
        "image.convert" => exact(
            params,
            &[
                ("inputTokens", batch),
                ("outputToken", token),
                ("quality", |v| number(v, 1, 100)),
                ("targetFormat", |v| {
                    matches!(v.as_str(), Some("jpg" | "png" | "webp"))
                }),
            ],
        ),
        "image.exif.read" | "image.file.preview" => exact(params, &[("inputToken", token)]),
        "image.exif.strip" => exact(params, &[("inputToken", token), ("outputToken", token)]),
        "image.ocr.run" => exact(
            params,
            &[
                ("inputToken", token),
                ("languages", |v| bounded_text(v, 64)),
            ],
        ),
        "image.output.write" | "image.recording.save" => {
            exact(params, &[("resourceId", id), ("outputToken", token)])
        }
        "image.blob.begin" => exact(
            params,
            &[
                ("mime", |v| {
                    matches!(v.as_str(), Some("image/png" | "image/jpeg" | "image/webp"))
                }),
                ("byteLength", |v| number(v, 1, 50 * 1024 * 1024)),
            ],
        ),
        "image.blob.append" | "image.recording.file.append" => {
            exact(
                params,
                &[
                    ("sessionId", id),
                    ("sequence", |v| number(v, 0, u32::MAX.into())),
                    ("base64", chunk),
                ],
            ) && {
                let s = params["base64"].as_str().unwrap();
                (s.len() / 4 * 3 - (s.len() - s.trim_end_matches('=').len()))
                    <= if method == "image.blob.append" {
                        512 * 1024
                    } else {
                        1024 * 1024
                    }
            }
        }
        "image.blob.finish" => exact(
            params,
            &[
                ("sessionId", id),
                ("byteLength", |v| number(v, 1, 50 * 1024 * 1024)),
                ("sha256", hash),
            ],
        ),
        "image.blob.cancel"
        | "image.recording.pause"
        | "image.recording.resume"
        | "image.recording.stop"
        | "image.recording.cancel"
        | "image.recording.file.cancel" => exact(params, &[("sessionId", id)]),
        "image.capture.capabilities"
        | "image.capture.shortcut.get"
        | "image.recording.shortcut.get"
        | "image.recording.capabilities" => exact(params, &[]),
        "image.capture.prepare" => exact(
            params,
            &[("mode", |v| {
                matches!(v.as_str(), Some("screenshot" | "recording"))
            })],
        ),
        "image.capture.commit"
        | "image.capture.ocr"
        | "image.capture.pin"
        | "image.clipboard.copy"
        | "image.recording.discard" => exact(params, &[("resourceId", id)]),
        "image.capture.shortcut.set" | "image.recording.shortcut.set" => {
            exact(params, &[("shortcut", |v| bounded_text(v, 128))])
        }
        "image.recording.prepare" => exact(
            params,
            &[
                ("source", |v| {
                    matches!(v.as_str(), Some("region" | "window" | "fullscreen"))
                }),
                ("options", options),
            ],
        ),
        "image.recording.start" => exact(
            params,
            &[
                ("sessionId", id),
                ("region", region),
                ("resolution", resolution),
                ("frameRate", rate),
            ],
        ),
        "image.recording.file.begin" => {
            exact(
                params,
                &[("mime", |v| bounded_text(v, 128)), ("extension", extension)],
            ) && {
                let mut parts = params["mime"].as_str().unwrap().split(';');
                parts.next()
                    == Some(if params["extension"] == "webm" {
                        "video/webm"
                    } else {
                        "video/mp4"
                    })
                    && parts.all(|p| {
                        p.trim()
                            .split_once('=')
                            .is_some_and(|(k, v)| !k.trim().is_empty() && !v.trim().is_empty())
                    })
            }
        }
        "image.recording.file.finish" => exact(
            params,
            &[
                ("sessionId", id),
                ("extension", extension),
                ("byteLength", |v| number(v, 1, 4 * 1024 * 1024 * 1024)),
                ("sha256", hash),
            ],
        ),
        _ => false,
    }
}
pub(super) fn valid_activation(
    window: &str,
    payload: &Value,
    trusted: bool,
    shortcut: bool,
) -> bool {
    if window == "pin" {
        return trusted && !shortcut && exact(payload, &[("resourceId", id)]);
    }
    if !matches!(window, "capture-overlay" | "recording-overlay") {
        return false;
    }
    if trusted {
        return shortcut && exact(payload, &[("source", |v| v == "globalShortcut")]);
    }
    if window == "capture-overlay" {
        exact(payload, &[("source", |v| v == "main")])
    } else {
        exact(
            payload,
            &[("source", |v| v == "main"), ("recordingOptions", options)],
        )
    }
}
pub(super) fn selection_fields(
    method: &str,
    params: &Value,
) -> Vec<(String, Option<usize>, &'static str, String)> {
    let mut fields = Vec::new();
    if let Some(tokens) = params.get("inputTokens").and_then(Value::as_array) {
        if matches!(method, "image.compress" | "image.convert") {
            for (i, token) in tokens.iter().enumerate() {
                fields.push((
                    "inputTokens".into(),
                    Some(i),
                    "file",
                    token.as_str().unwrap_or_default().into(),
                ));
            }
        }
    }
    if matches!(
        method,
        "image.exif.read" | "image.exif.strip" | "image.ocr.run" | "image.file.preview"
    ) {
        fields.push((
            "inputToken".into(),
            None,
            "file",
            params["inputToken"].as_str().unwrap_or_default().into(),
        ));
    }
    let output = match method {
        "image.compress" | "image.convert" | "image.exif.strip" => Some("directory"),
        "image.output.write" | "image.recording.save" => Some("save"),
        _ => None,
    };
    if let Some(kind) = output {
        fields.push((
            "outputToken".into(),
            None,
            kind,
            params["outputToken"].as_str().unwrap_or_default().into(),
        ));
    }
    fields
}

pub(super) const PERMISSIONS: [&str; 5] = [
    "host.theme.read",
    "host.ui.auxiliary",
    "host.ui.shortcuts",
    "host.image.process",
    "host.image.capture",
];
pub(super) fn runtime_policy() -> Value {
    serde_json::from_str(include_str!(
        "../../../.github/catalog/image-runtime-policy.json"
    ))
    .expect("valid Image runtime policy")
}
pub(super) fn runtime_paths(os: &str, arch: &str) -> Option<(String, Vec<String>)> {
    let policy = runtime_policy();
    let (triple, target) = policy["targets"]
        .as_object()?
        .iter()
        .find(|(_, target)| target["os"] == os && target["arch"] == arch)?;
    let mut paths = vec![
        format!(
            "tesseract/bin/tesseract{}",
            if os == "windows" { ".exe" } else { "" }
        ),
        "tesseract/VERSION".into(),
        "notices/tessdata-LICENSE".into(),
        "notices/THIRD_PARTY_NOTICES.md".into(),
    ];
    for name in policy["tessdata"]["languages"].as_array()? {
        paths.push(format!("tesseract/tessdata/{}.traineddata", name.as_str()?));
    }
    for name in policy["licenses"]
        .as_array()?
        .iter()
        .chain(target["licenses"].as_array()?)
    {
        paths.push(format!("notices/licenses/{}-copyright", name.as_str()?));
    }
    if os == "linux" {
        paths.extend(
            [
                "gstreamer/VERSION",
                "notices/GStreamer-LGPL-2.1.txt",
                "notices/gstreamer-plugins-base-copyright",
                "notices/gstreamer-plugins-good-copyright",
                "notices/libvpx-copyright",
            ]
            .map(str::to_string),
        );
        for name in policy["gstreamer"]["plugins"].as_array()? {
            paths.push(format!("gstreamer/plugins/{}", name.as_str()?));
        }
        for name in policy["gstreamer"]["libraries"].as_array()? {
            paths.push(format!("gstreamer/lib/{}", name.as_str()?));
        }
    }
    Some((triple.clone(), paths))
}

pub(super) fn known_error(code: &str) -> bool {
    [
        "IMAGE_BLOB_CHECKSUM_MISMATCH",
        "IMAGE_BLOB_CHUNK_INVALID",
        "IMAGE_BLOB_CHUNK_TOO_LARGE",
        "IMAGE_BLOB_CONTENT_INVALID",
        "IMAGE_BLOB_DIMENSIONS_INVALID",
        "IMAGE_BLOB_IO_FAILED",
        "IMAGE_BLOB_LENGTH_MISMATCH",
        "IMAGE_BLOB_NOT_FOUND",
        "IMAGE_BLOB_SEQUENCE_INVALID",
        "IMAGE_BLOB_STALE",
        "IMAGE_CAPTURE_CANCELLED",
        "IMAGE_CAPTURE_FAILED",
        "IMAGE_CAPTURE_FORMAT_UNSUPPORTED",
        "IMAGE_CAPTURE_MODE_UNAVAILABLE",
        "IMAGE_CAPTURE_NOT_IMPLEMENTED",
        "IMAGE_CAPTURE_PERMISSION_REQUIRED",
        "IMAGE_CLIPBOARD_FAILED",
        "IMAGE_DATA_DIRECTORY_UNAVAILABLE",
        "IMAGE_DIMENSIONS_INVALID",
        "IMAGE_EVENT_FAILED",
        "IMAGE_EXIF_FAILED",
        "IMAGE_EXIF_UNSUPPORTED",
        "IMAGE_INVALID_PARAMS",
        "IMAGE_OCR_CANCELLED",
        "IMAGE_OCR_FAILED",
        "IMAGE_OCR_LANGUAGE_UNSUPPORTED",
        "IMAGE_OCR_OUTPUT_TOO_LARGE",
        "IMAGE_OCR_RUNTIME_INVALID",
        "IMAGE_OCR_TIMEOUT",
        "IMAGE_OCR_UNAVAILABLE",
        "IMAGE_OUTPUT_FAILED",
        "IMAGE_PROCESSING_FAILED",
        "IMAGE_RECORDING_ACTIVE",
        "IMAGE_RECORDING_BACKEND_FAILED",
        "IMAGE_RECORDING_CHECKSUM_MISMATCH",
        "IMAGE_RECORDING_CHUNK_INVALID",
        "IMAGE_RECORDING_CHUNK_SEQUENCE_INVALID",
        "IMAGE_RECORDING_CHUNK_TOO_LARGE",
        "IMAGE_RECORDING_CONTENT_INVALID",
        "IMAGE_RECORDING_FAILED",
        "IMAGE_RECORDING_INTERRUPTED",
        "IMAGE_RECORDING_IO_FAILED",
        "IMAGE_RECORDING_LENGTH_MISMATCH",
        "IMAGE_RECORDING_MICROPHONE_UNAVAILABLE",
        "IMAGE_RECORDING_REGION_INVALID",
        "IMAGE_RECORDING_RESOURCE_INVALID",
        "IMAGE_RECORDING_SESSION_INVALID",
        "IMAGE_RECORDING_STATE_INVALID",
        "IMAGE_RECORDING_SYSTEM_AUDIO_UNAVAILABLE",
        "IMAGE_RECORDING_TOO_LARGE",
        "IMAGE_RECORDING_UNAVAILABLE",
        "IMAGE_RECORDING_WINDOW_UNAVAILABLE",
        "IMAGE_REQUEST_TOO_LARGE",
        "IMAGE_RESOURCE_EXPIRED",
        "IMAGE_RESOURCE_INVALID",
        "IMAGE_RESOURCE_NOT_FOUND",
        "IMAGE_RESOURCE_STALE",
        "IMAGE_SELECTION_INVALID",
        "IMAGE_SERVICE_ACCEPT_FAILED",
        "IMAGE_SERVICE_ALREADY_RUNNING",
        "IMAGE_SERVICE_ARGUMENT_INVALID",
        "IMAGE_SERVICE_AUTH_FAILED",
        "IMAGE_SERVICE_CONNECT_FAILED",
        "IMAGE_SERVICE_DISCONNECTED",
        "IMAGE_SERVICE_ENDPOINT_INVALID",
        "IMAGE_SERVICE_ENDPOINT_READ_FAILED",
        "IMAGE_SERVICE_ENDPOINT_WRITE_FAILED",
        "IMAGE_SERVICE_FAILED",
        "IMAGE_SERVICE_HANDSHAKE_FAILED",
        "IMAGE_SERVICE_HANDSHAKE_TIMEOUT",
        "IMAGE_SERVICE_LEASE_FAILED",
        "IMAGE_SERVICE_NOT_CONNECTED",
        "IMAGE_SERVICE_NOT_RUNNING",
        "IMAGE_SERVICE_RECOVERY_FAILED",
        "IMAGE_SERVICE_REQUEST_INVALID",
        "IMAGE_SERVICE_REQUEST_TIMEOUT",
        "IMAGE_SERVICE_REQUEST_TOO_LARGE",
        "IMAGE_SERVICE_RESPONSE_INVALID",
        "IMAGE_SERVICE_RESPONSE_TOO_LARGE",
        "IMAGE_SERVICE_START_FAILED",
        "IMAGE_SERVICE_START_TIMEOUT",
        "IMAGE_SERVICE_STOPPED",
        "IMAGE_SERVICE_VERSION_UNSUPPORTED",
        "IMAGE_SETTINGS_FAILED",
        "IMAGE_SHORTCUT_ACK_INVALID",
        "IMAGE_SHORTCUT_CONFLICT",
        "IMAGE_SHORTCUT_INVALID",
        "NATIVE_SERVICE_METHOD_NOT_FOUND",
    ]
    .contains(&code)
}
fn shortcut_entries(value: &Value) -> bool {
    value.as_array().is_some_and(|entries| {
        entries.len() <= 2
            && entries.iter().all(|entry| {
                exact(
                    entry,
                    &[
                        ("id", |v| {
                            matches!(v.as_str(), Some("capture" | "recording"))
                        }),
                        ("accelerator", |v| bounded_text(v, 128)),
                        ("windowId", |v| {
                            matches!(v.as_str(), Some("capture-overlay" | "recording-overlay"))
                        }),
                        ("payload", |v| {
                            exact(v, &[("source", |v| v == "globalShortcut")])
                        }),
                    ],
                )
            })
    })
}
pub(super) fn public_event(mut event: Value) -> Option<Value> {
    let kind = event.get("type")?.as_str()?;
    let valid = match kind {
        "image.resource.release" => exact(
            &event,
            &[
                ("type", |v| v == "image.resource.release"),
                ("resourceId", id),
            ],
        ),
        "image.capture.failed" => exact(
            &event,
            &[
                ("type", |v| v == "image.capture.failed"),
                ("code", |v| v.as_str().is_some_and(known_error)),
                ("message", |v| v.as_str().is_some_and(|s| s.len() <= 2048)),
            ],
        ),
        "image.recording.error" => exact(
            &event,
            &[
                ("type", |v| v == "image.recording.error"),
                ("sessionId", id),
                ("code", |v| v.as_str().is_some_and(known_error)),
                ("message", |v| v.as_str().is_some_and(|s| s.len() <= 2048)),
            ],
        ),
        "image.recording.completed" => {
            exact(
                &event,
                &[
                    ("type", |v| v == "image.recording.completed"),
                    ("resourceId", id),
                    ("mime", |v| {
                        matches!(v.as_str(), Some("video/mp4" | "video/webm"))
                    }),
                    ("byteLength", |v| number(v, 1, 4 * 1024 * 1024 * 1024)),
                    ("width", |v| number(v, 0, 32768)),
                    ("height", |v| number(v, 0, 32768)),
                ],
            ) && event["width"].as_u64()? * event["height"].as_u64()? <= 100_000_000
                && event["byteLength"].as_u64()?
                    <= if event["mime"].as_str()?.starts_with("video/") {
                        4 * 1024 * 1024 * 1024
                    } else {
                        50 * 1024 * 1024
                    }
        }
        "host.ui.open" => exact(
            &event,
            &[
                ("type", |v| v == "host.ui.open"),
                ("windowId", |v| v == "pin"),
                ("payload", |v| exact(v, &[("resourceId", id)])),
            ],
        ),
        "host.shortcuts.sync" => exact(
            &event,
            &[
                ("type", |v| v == "host.shortcuts.sync"),
                ("entries", shortcut_entries),
            ],
        ),
        _ => false,
    };
    if !valid {
        return None;
    }
    if matches!(kind, "image.capture.failed" | "image.recording.error") {
        event["message"] = Value::String("Image service operation failed".into());
    }
    super::frame_resource::public_image_value(&event).then_some(event)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn recording_completion_requires_video_media() {
        for mime in ["image/png", "image/jpeg", "image/webp"] {
            assert!(public_event(json!({"type":"image.recording.completed","resourceId":"video-1","mime":mime,"byteLength":10,"width":2,"height":2})).is_none());
        }
        assert!(public_event(json!({"type":"image.recording.completed","resourceId":"video-1","mime":"video/mp4","byteLength":10,"width":0,"height":0})).is_some());
    }
    #[test]
    fn native_image_events_reject_private_and_unknown_fields() {
        assert!(
            public_event(json!({"type":"image.resource.release","resourceId":"resource-1"}))
                .is_some()
        );
        for event in [
            json!({"type":"image.unknown","value":true}),
            json!({"type":"image.resource.release","resourceId":"id","generation":"private"}),
            json!({"type":"image.recording.completed","resourceId":"id","mime":"image/svg+xml","byteLength":4,"width":1,"height":1}),
        ] {
            assert!(public_event(event).is_none());
        }
        assert_eq!(public_event(json!({"type":"image.capture.failed","code":"IMAGE_CAPTURE_FAILED","message":"Cannot read /Users/private"})).unwrap()["message"],"Image service operation failed");
    }

    #[test]
    fn capture_permission_event_preserves_only_the_public_code() {
        let event = public_event(json!({
            "type":"image.capture.failed", "code":"IMAGE_CAPTURE_PERMISSION_REQUIRED",
            "message":"Cannot access /Users/private"
        })).expect("permission errors must reach the app");
        assert_eq!(event["code"], "IMAGE_CAPTURE_PERMISSION_REQUIRED");
        assert_eq!(event["message"], "Image service operation failed");
    }

    #[test]
    fn validates_exact_bounded_image_dtos() {
        for (method, params) in [
            (
                "image.blob.begin",
                json!({"mime":"image/png", "byteLength":1}),
            ),
            (
                "image.blob.append",
                json!({"sessionId":"id", "sequence":0, "base64":"YQ=="}),
            ),
            (
                "image.compress",
                json!({"inputTokens":["in"],"outputToken":"out","quality":80}),
            ),
            (
                "image.recording.prepare",
                json!({"source":"region", "options":{"resolution":"original","frameRate":120,"systemAudio":false,"microphone":true}}),
            ),
            (
                "image.recording.file.begin",
                json!({"mime":"video/webm;codecs=vp8,opus","extension":"webm"}),
            ),
        ] {
            assert!(valid_params(method, &params), "{method}");
        }
        for (method, params) in [
            ("image.capture.anything", json!({})),
            (
                "image.capture.prepare",
                json!({"mode":"screenshot","path":"/private"}),
            ),
            (
                "image.convert",
                json!({"inputTokens":["x"],"outputToken":"y","quality":80,"targetFormat":"svg"}),
            ),
            (
                "image.blob.append",
                json!({"sessionId":"id", "sequence":0, "base64":"??"}),
            ),
            (
                "image.blob.begin",
                json!({"mime":"image/png", "byteLength":52428801u64}),
            ),
            (
                "image.recording.start",
                json!({"sessionId":"id","region":{"x":0,"y":0,"width":32768,"height":32768},"resolution":"720","frameRate":30}),
            ),
        ] {
            assert!(!valid_params(method, &params), "{method}");
        }
    }
    #[test]
    fn main_and_trusted_activations_have_disjoint_exact_payloads() {
        assert!(valid_activation(
            "capture-overlay",
            &json!({"source":"main"}),
            false,
            false
        ));
        assert!(valid_activation(
            "recording-overlay",
            &json!({"source":"main","recordingOptions":{"resolution":"1080","frameRate":60,"systemAudio":false,"microphone":true}}),
            false,
            false
        ));
        assert!(valid_activation(
            "capture-overlay",
            &json!({"source":"globalShortcut"}),
            true,
            true
        ));
        assert!(valid_activation(
            "pin",
            &json!({"resourceId":"resource-1"}),
            true,
            false
        ));
        for payload in [
            json!({}),
            json!({"source":"globalShortcut"}),
            json!({"source":"main","extra":true}),
        ] {
            assert!(!valid_activation("capture-overlay", &payload, false, false));
        }
        assert!(!valid_activation(
            "pin",
            &json!({"resourceId":"id"}),
            false,
            false
        ));
        assert!(!valid_activation(
            "recording-overlay",
            &json!({"source":"main"}),
            false,
            false
        ));
    }
}
