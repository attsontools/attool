use super::commands::PluginCommandError;
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io,
    path::{Path, PathBuf},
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
    binding: FileBinding,
}

struct FileBinding {
    path: PathBuf,
    identities: Vec<FileIdentity>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FileIdentity {
    volume: u64,
    index: u128,
}

impl VerifiedResource {
    pub fn binding_is_current(&self) -> bool {
        open_bound_file(&self.binding.path)
            .ok()
            .is_some_and(|(current, identities)| {
                identities == self.binding.identities
                    && same_file(&self.file, &current)
                    && current
                        .metadata()
                        .is_ok_and(|metadata| metadata.len() == self.descriptor.byte_length)
            })
    }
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
        let (file, identities) = open_bound_file(&path).map_err(|_| invalid_resource())?;
        let metadata = file.metadata().map_err(|_| invalid_resource())?;
        if !metadata.is_file() || metadata.len() != self.byte_length {
            return Err(invalid_resource());
        }
        let resource = VerifiedResource {
            binding: FileBinding {
                path: path.clone(),
                identities,
            },
            descriptor: Self { path, ..self },
            file,
            valid,
        };
        if !(resource.valid)() || !resource.binding_is_current() {
            return Err(invalid_resource());
        }
        Ok(resource)
    }
}

pub(super) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn same_file(left: &File, right: &File) -> bool {
    let (Ok(left_metadata), Ok(right_metadata)) = (left.metadata(), right.metadata()) else {
        return false;
    };
    if !left_metadata.is_file()
        || !right_metadata.is_file()
        || left_metadata.len() != right_metadata.len()
    {
        return false;
    }
    match (file_identity(left), file_identity(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

#[cfg(unix)]
fn file_identity(file: &File) -> io::Result<FileIdentity> {
    use std::os::unix::fs::MetadataExt;
    let metadata = file.metadata()?;
    Ok(FileIdentity {
        volume: metadata.dev(),
        index: u128::from(metadata.ino()),
    })
}

#[cfg(windows)]
fn file_identity(file: &File) -> io::Result<FileIdentity> {
    use std::{ffi::c_void, os::windows::io::AsRawHandle};
    #[repr(C)]
    struct FileIdInfo {
        volume: u64,
        index: [u8; 16],
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetFileInformationByHandleEx(
            handle: *mut c_void,
            class: i32,
            info: *mut c_void,
            size: u32,
        ) -> i32;
    }
    let mut info = FileIdInfo {
        volume: 0,
        index: [0; 16],
    };
    const FILE_ID_INFO: i32 = 18;
    let result = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FILE_ID_INFO,
            std::ptr::addr_of_mut!(info).cast(),
            std::mem::size_of::<FileIdInfo>() as u32,
        )
    };
    if result == 0 {
        return Err(io::Error::last_os_error());
    }
    if info.index == [0; 16] {
        return Err(io::Error::other("File identity is unavailable"));
    }
    Ok(FileIdentity {
        volume: info.volume,
        index: u128::from_le_bytes(info.index),
    })
}

#[cfg(unix)]
fn resource_open_flags(os: &str, architecture: &str, directory: bool) -> io::Result<i32> {
    let (no_follow, directory_flag, close_on_exec, nonblock) = match (os, architecture) {
        ("macos", "aarch64" | "x86_64") => (0x100, 0x100000, 0x1000000, 4),
        ("linux", "x86_64") => (0x20000, 0x10000, 0x80000, 0x800),
        ("linux", "aarch64") => (0x8000, 0x4000, 0x80000, 0x800),
        _ => return Err(io::Error::other("Resource open flags are unavailable")),
    };
    Ok(no_follow | close_on_exec | nonblock | if directory { directory_flag } else { 0 })
}

#[cfg(unix)]
fn open_bound_file(path: &Path) -> io::Result<(File, Vec<FileIdentity>)> {
    use std::{
        ffi::CString,
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::ffi::OsStrExt,
        },
        path::Component,
    };
    extern "C" {
        fn openat(directory: i32, path: *const std::ffi::c_char, flags: i32, ...) -> i32;
    }
    let mut components = path.components();
    if components.next() != Some(Component::RootDir) {
        return Err(io::Error::other("Resource path is invalid"));
    }
    let components: Vec<_> = components.collect();
    if components.is_empty()
        || components
            .iter()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err(io::Error::other("Resource path is invalid"));
    }
    let mut current = File::open("/")?;
    let mut identities = vec![file_identity(&current)?];
    for (index, component) in components.iter().enumerate() {
        let name = CString::new(component.as_os_str().as_bytes())?;
        let directory = index + 1 < components.len();
        let flags = resource_open_flags(std::env::consts::OS, std::env::consts::ARCH, directory)?;
        let handle = unsafe { openat(current.as_raw_fd(), name.as_ptr(), flags) };
        if handle < 0 {
            return Err(io::Error::last_os_error());
        }
        current = unsafe { File::from_raw_fd(handle) };
        let metadata = current.metadata()?;
        if (directory && !metadata.is_dir()) || (!directory && !metadata.is_file()) {
            return Err(io::Error::other("Resource binding is invalid"));
        }
        identities.push(file_identity(&current)?);
    }
    Ok((current, identities))
}

#[cfg(windows)]
fn open_bound_file(path: &Path) -> io::Result<(File, Vec<FileIdentity>)> {
    use std::{
        fs::OpenOptions,
        os::windows::fs::{MetadataExt, OpenOptionsExt},
    };
    if !path.is_absolute() {
        return Err(io::Error::other("Resource path is invalid"));
    }
    let ancestors: Vec<_> = path.ancestors().collect();
    let mut directories = Vec::new();
    let mut identities = Vec::new();
    const OPEN_REPARSE_POINT: u32 = 0x00200000;
    const BACKUP_SEMANTICS: u32 = 0x02000000;
    const REPARSE_POINT: u32 = 0x400;
    for (index, component) in ancestors.iter().rev().enumerate() {
        let directory = index + 1 < ancestors.len();
        let mut options = OpenOptions::new();
        options.custom_flags(OPEN_REPARSE_POINT | if directory { BACKUP_SEMANTICS } else { 0 });
        if directory {
            // Pin ancestors against replacement until the final no-reparse open completes.
            options.access_mode(0).share_mode(3);
        } else {
            options.read(true).share_mode(7);
        }
        let file = options.open(component)?;
        let metadata = file.metadata()?;
        if metadata.file_attributes() & REPARSE_POINT != 0
            || (directory && !metadata.is_dir())
            || (!directory && !metadata.is_file())
        {
            return Err(io::Error::other("Resource binding is invalid"));
        }
        identities.push(file_identity(&file)?);
        if directory {
            directories.push(file);
        } else {
            return Ok((file, identities));
        }
    }
    Err(io::Error::other("Resource path is invalid"))
}

#[cfg(not(any(unix, windows)))]
fn file_identity(_file: &File) -> io::Result<FileIdentity> {
    Err(io::Error::other("File identity is unavailable"))
}

#[cfg(not(any(unix, windows)))]
fn open_bound_file(_path: &Path) -> io::Result<(File, Vec<FileIdentity>)> {
    Err(io::Error::other("Resource binding is unavailable"))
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
    #[cfg(unix)]
    fn resource_open_flags_preserve_no_follow_and_directory_semantics_for_each_release_abi() {
        for (os, architecture, file_flags, directory_flags) in [
            ("linux", "aarch64", 0x88800, 0x8c800),
            ("linux", "x86_64", 0xa0800, 0xb0800),
            ("macos", "aarch64", 0x1000104, 0x1100104),
            ("macos", "x86_64", 0x1000104, 0x1100104),
        ] {
            assert_eq!(
                resource_open_flags(os, architecture, false).unwrap(),
                file_flags,
                "{os}/{architecture} regular file ABI"
            );
            assert_eq!(
                resource_open_flags(os, architecture, true).unwrap(),
                directory_flags,
                "{os}/{architecture} directory ABI"
            );
        }
        assert!(resource_open_flags("linux", "unsupported", true).is_err());
        assert!(resource_open_flags("unsupported", "aarch64", false).is_err());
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
    #[cfg(windows)]
    fn equal_size_and_timestamps_cannot_replace_a_windows_resource_identity() {
        use std::os::windows::{fs::MetadataExt, io::AsRawHandle};
        #[repr(C)]
        struct FileTime {
            low: u32,
            high: u32,
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn SetFileTime(
                file: *mut std::ffi::c_void,
                creation: *const FileTime,
                access: *const FileTime,
                modified: *const FileTime,
            ) -> i32;
        }
        let time = |ticks: u64| FileTime {
            low: ticks as u32,
            high: (ticks >> 32) as u32,
        };
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("media");
        std::fs::write(&path, b"hello").unwrap();
        let verified = descriptor(root.path(), "image/png", 5)
            .verify(root.path(), "resource-1", 0, Arc::new(|| true))
            .unwrap();
        let metadata = verified.file.metadata().unwrap();
        std::fs::rename(&path, root.path().join("old")).unwrap();
        std::fs::write(&path, b"other").unwrap();
        let replacement = File::options().read(true).write(true).open(&path).unwrap();
        assert_ne!(
            unsafe {
                SetFileTime(
                    replacement.as_raw_handle(),
                    &time(metadata.creation_time()),
                    std::ptr::null(),
                    &time(metadata.last_write_time()),
                )
            },
            0
        );
        let replaced = replacement.metadata().unwrap();
        assert_eq!(metadata.len(), replaced.len());
        assert_eq!(metadata.creation_time(), replaced.creation_time());
        assert_eq!(metadata.last_write_time(), replaced.last_write_time());
        assert!(!same_file(&verified.file, &replacement));
        assert!(!verified.binding_is_current());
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
