use super::commands::PluginCommandError;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, Metadata},
    path::Path,
    sync::Arc,
};

pub(super) const RESOURCE_NAMESPACE: &str = "__host_resources/";
pub(super) type ResourceValidity = Arc<dyn Fn() -> bool + Send + Sync>;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct PrivateResourceDescriptor {
    pub resource_id: String,
    pub path: std::path::PathBuf,
    pub mime: String,
    pub byte_length: u64,
    pub generation: String,
    pub expires_at_ms: u64,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicFrameResource {
    pub resource_id: String,
    pub url: String,
    pub mime: String,
    pub byte_length: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
}

pub(super) struct VerifiedResource {
    pub descriptor: PrivateResourceDescriptor,
    pub file: File,
    pub valid: ResourceValidity,
}

impl PrivateResourceDescriptor {
    pub fn verify(
        self,
        root: &Path,
        id: &str,
        now: u64,
        valid: ResourceValidity,
    ) -> Result<VerifiedResource, PluginCommandError> {
        let max_bytes = match self.mime.as_str() {
            "image/png" | "image/jpeg" | "image/webp" => 50 * 1024 * 1024,
            "video/mp4" | "video/webm" => 4 * 1024 * 1024 * 1024,
            _ => return Err(invalid_resource()),
        };
        let dimensions_valid = match (self.width, self.height) {
            (None, None) | (Some(0), Some(0)) => true,
            (Some(w), Some(h)) => {
                w > 0
                    && h > 0
                    && w <= 32_768
                    && h <= 32_768
                    && u64::from(w) * u64::from(h) <= 100_000_000
            }
            _ => false,
        };
        if !valid_id(id)
            || self.resource_id != id
            || !valid_id(&self.generation)
            || self.byte_length == 0
            || self.byte_length > max_bytes
            || now > self.expires_at_ms
            || !dimensions_valid
            || !(valid)()
        {
            return Err(invalid_resource());
        }
        let root = root.canonicalize().map_err(|_| invalid_resource())?;
        let path = self.path.canonicalize().map_err(|_| invalid_resource())?;
        if !path.starts_with(&root) || path == root {
            return Err(invalid_resource());
        }
        let metadata = fs::metadata(&path).map_err(|_| invalid_resource())?;
        if !metadata.is_file() || metadata.len() != self.byte_length {
            return Err(invalid_resource());
        }
        let file = File::open(&path).map_err(|_| invalid_resource())?;
        if self.path.canonicalize().map_err(|_| invalid_resource())? != path
            || !same_file(&metadata, &file.metadata().map_err(|_| invalid_resource())?)
        {
            return Err(invalid_resource());
        }
        Ok(VerifiedResource {
            descriptor: Self { path, ..self },
            file,
            valid,
        })
    }
}

pub(super) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

pub(super) fn same_file(left: &Metadata, right: &Metadata) -> bool {
    if !left.is_file() || !right.is_file() || left.len() != right.len() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        left.dev() == right.dev() && left.ino() == right.ino()
    }
    #[cfg(not(unix))]
    {
        left.created().ok() == right.created().ok() && left.modified().ok() == right.modified().ok()
    }
}

pub(super) fn now_ms() -> u64 {
    chrono::Utc::now().timestamp_millis().max(0) as u64
}

pub(super) fn invalid_resource() -> PluginCommandError {
    PluginCommandError::new(
        "HOST_RESOURCE_INVALID",
        "Frame resource is unavailable or invalid",
    )
}

pub(super) fn public_image_value(value: &serde_json::Value) -> bool {
    let mut pending = vec![value];
    while let Some(value) = pending.pop() {
        match value {
            serde_json::Value::Object(object) => {
                for (key, value) in object {
                    let key = key.to_ascii_lowercase();
                    if key.contains("path")
                        || matches!(key.as_str(), "windowhandle" | "nativehandle" | "handle")
                    {
                        return false;
                    }
                    pending.push(value);
                }
            }
            serde_json::Value::Array(values) => pending.extend(values),
            serde_json::Value::String(value) => {
                let bytes = value.as_bytes();
                if value.starts_with('/')
                    || value.starts_with("\\")
                    || value.starts_with("file:")
                    || bytes.len() > 2
                        && bytes[0].is_ascii_alphabetic()
                        && bytes[1] == b':'
                        && matches!(bytes[2], b'/' | b'\\')
                {
                    return false;
                }
            }
            _ => {}
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn descriptor(root: &Path, mime: &str, length: u64) -> PrivateResourceDescriptor {
        serde_json::from_value(json!({"resourceId":"resource-1","path":root.join("media"),"mime":mime,"byteLength":length,"generation":"generation-1","expiresAtMs":1000})).unwrap()
    }
    #[test]
    fn verifies_service_files_without_exposing_private_fields() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("media"), b"hello").unwrap();
        let verified = descriptor(dir.path(), "image/png", 5)
            .verify(dir.path(), "resource-1", 500, Arc::new(|| true))
            .unwrap();
        assert_eq!(verified.file.metadata().unwrap().len(), 5);
    }
    #[test]
    fn rejects_outside_files_directories_mime_lengths_expiry_and_stale_ids() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("media"), b"hello").unwrap();
        std::fs::write(outside.path().join("media"), b"hello").unwrap();
        for value in [
            descriptor(outside.path(), "image/png", 5),
            descriptor(dir.path(), "text/html", 5),
            descriptor(dir.path(), "image/png", 4),
            descriptor(dir.path(), "image/png", 0),
            descriptor(dir.path(), "image/png", 51 * 1024 * 1024),
        ] {
            assert!(value
                .verify(dir.path(), "resource-1", 500, Arc::new(|| true))
                .is_err());
        }
        assert!(descriptor(dir.path(), "image/png", 5)
            .verify(dir.path(), "other", 500, Arc::new(|| true))
            .is_err());
        assert!(descriptor(dir.path(), "image/png", 5)
            .verify(dir.path(), "resource-1", 1001, Arc::new(|| true))
            .is_err());
        assert!(descriptor(dir.path(), "image/png", 5)
            .verify(dir.path(), "resource-1", 500, Arc::new(|| false))
            .is_err());
        std::fs::remove_file(dir.path().join("media")).unwrap();
        std::fs::create_dir(dir.path().join("media")).unwrap();
        assert!(descriptor(dir.path(), "image/png", 5)
            .verify(dir.path(), "resource-1", 500, Arc::new(|| true))
            .is_err());
    }
    #[test]
    fn rejects_unbounded_dimensions_and_symlinks_outside_the_root() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("media"), b"hello").unwrap();
        for (width, height) in [
            (Some(32769), Some(1)),
            (Some(10001), Some(10000)),
            (Some(1), None),
            (Some(0), Some(10)),
        ] {
            let mut d = descriptor(dir.path(), "image/png", 5);
            d.width = width;
            d.height = height;
            assert!(d
                .verify(dir.path(), "resource-1", 500, Arc::new(|| true))
                .is_err());
        }
        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().unwrap();
            std::fs::write(outside.path().join("secret"), b"hello").unwrap();
            std::fs::remove_file(dir.path().join("media")).unwrap();
            std::os::unix::fs::symlink(outside.path().join("secret"), dir.path().join("media"))
                .unwrap();
            let error = descriptor(dir.path(), "image/png", 5)
                .verify(dir.path(), "resource-1", 500, Arc::new(|| true))
                .err()
                .unwrap();
            assert!(!error
                .message
                .contains(&outside.path().to_string_lossy().to_string()));
        }
    }
    #[test]
    fn private_paths_descriptors_and_handles_cannot_enter_public_events() {
        for value in [
            json!({"type":"image.pin","resource":{"path":"/private/cache.png"}}),
            json!({"payload":{"windowHandle":3}}),
            json!({"message":"C:\\private\\file"}),
            json!({"payload":{"name":"/tmp/secret"}}),
        ] {
            assert!(!public_image_value(&value));
        }
        assert!(public_image_value(
            &json!({"type":"image.pin","resourceId":"uuid","payload":{"source":"globalShortcut"}})
        ));
    }
}
