use std::{fs, path::Path};

pub(crate) fn ensure_legacy_service_capabilities(app_data_dir: &Path) -> Result<(), String> {
    ensure_aria2_takeover_capability(app_data_dir)?;
    ensure_clipboard_takeover_capability(app_data_dir)
}

fn ensure_aria2_takeover_capability(app_data_dir: &Path) -> Result<(), String> {
    if !app_data_dir.join("aria2-tasks.sqlite3").is_file() {
        return Ok(());
    }
    let service_data_dir = app_data_dir.join("aria2");
    fs::create_dir_all(&service_data_dir)
        .map_err(|error| format!("创建 Aria2 服务数据目录失败：{error}"))?;
    let capability = service_data_dir.join("takeover-capability-v1");
    if fs::read(&capability).ok().as_deref() == Some(b"1\n") {
        return Ok(());
    }
    fs::write(capability, b"1\n").map_err(|error| format!("写入 Aria2 接管能力标记失败：{error}"))
}

fn ensure_clipboard_takeover_capability(app_data_dir: &Path) -> Result<(), String> {
    let service_data_dir = app_data_dir.join("clipboard");
    if !service_data_dir.join("clipboard_history.sqlite3").is_file() {
        return Ok(());
    }
    let capability = service_data_dir.join("clipboard-takeover-capability-v1");
    if fs::read(&capability).ok().as_deref() == Some(b"1\n") {
        return Ok(());
    }
    fs::write(capability, b"1\n").map_err(|error| format!("写入剪贴板接管能力标记失败：{error}"))
}

#[cfg(test)]
mod tests {
    use super::ensure_legacy_service_capabilities;

    #[test]
    fn does_not_create_aria2_data_without_a_legacy_database() {
        let directory = tempfile::tempdir().unwrap();

        ensure_legacy_service_capabilities(directory.path()).unwrap();

        assert!(!directory.path().join("aria2").exists());
    }

    #[test]
    fn writes_an_idempotent_capability_without_modifying_the_legacy_database() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("aria2-tasks.sqlite3");
        let original = b"legacy-download-history";
        std::fs::write(&database, original).unwrap();
        let before = std::fs::metadata(&database).unwrap();

        ensure_legacy_service_capabilities(directory.path()).unwrap();
        ensure_legacy_service_capabilities(directory.path()).unwrap();

        assert_eq!(std::fs::read(&database).unwrap(), original);
        let after = std::fs::metadata(&database).unwrap();
        assert_eq!(after.len(), before.len());
        assert_eq!(after.modified().unwrap(), before.modified().unwrap());
        assert_eq!(
            std::fs::read(directory.path().join("aria2/takeover-capability-v1")).unwrap(),
            b"1\n"
        );
    }

    #[test]
    fn rejects_startup_when_the_capability_directory_cannot_be_created() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("aria2-tasks.sqlite3"), b"legacy").unwrap();
        std::fs::write(directory.path().join("aria2"), b"not-a-directory").unwrap();

        let error = ensure_legacy_service_capabilities(directory.path()).unwrap_err();

        assert!(error.starts_with("创建 Aria2 服务数据目录失败："));
    }

    #[test]
    fn does_not_create_clipboard_data_without_a_legacy_database() {
        let directory = tempfile::tempdir().unwrap();

        ensure_legacy_service_capabilities(directory.path()).unwrap();

        assert!(!directory.path().join("clipboard").exists());
    }

    #[test]
    fn prepares_clipboard_takeover_without_opening_or_rewriting_user_data() {
        let directory = tempfile::tempdir().unwrap();
        let clipboard = directory.path().join("clipboard");
        std::fs::create_dir_all(clipboard.join("assets")).unwrap();
        let files = [
            ("clipboard_history.sqlite3", b"unopened-database".as_slice()),
            ("assets/image.png", b"unchanged-image".as_slice()),
            (
                "clipboard-takeover.json",
                b"existing-owner-marker".as_slice(),
            ),
        ];
        let before = files.map(|(name, bytes)| {
            let path = clipboard.join(name);
            std::fs::write(&path, bytes).unwrap();
            (
                path.clone(),
                bytes,
                std::fs::metadata(path).unwrap().modified().unwrap(),
            )
        });

        ensure_legacy_service_capabilities(directory.path()).unwrap();
        let capability = clipboard.join("clipboard-takeover-capability-v1");
        assert_eq!(std::fs::read(&capability).unwrap(), b"1\n");
        let modified = std::fs::metadata(&capability).unwrap().modified().unwrap();
        ensure_legacy_service_capabilities(directory.path()).unwrap();

        assert_eq!(
            std::fs::metadata(capability).unwrap().modified().unwrap(),
            modified
        );
        for (path, bytes, modified) in before {
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
            assert_eq!(
                std::fs::metadata(path).unwrap().modified().unwrap(),
                modified
            );
        }
        assert!(!directory.path().join("aria2").exists());
    }

    #[test]
    fn prepares_both_service_capabilities_when_both_databases_exist() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("aria2-tasks.sqlite3"), b"legacy").unwrap();
        let clipboard = directory.path().join("clipboard");
        std::fs::create_dir(&clipboard).unwrap();
        std::fs::write(clipboard.join("clipboard_history.sqlite3"), b"legacy").unwrap();

        ensure_legacy_service_capabilities(directory.path()).unwrap();

        assert_eq!(
            std::fs::read(directory.path().join("aria2/takeover-capability-v1")).unwrap(),
            b"1\n"
        );
        assert_eq!(
            std::fs::read(clipboard.join("clipboard-takeover-capability-v1")).unwrap(),
            b"1\n"
        );
    }

    #[test]
    fn rejects_startup_when_the_clipboard_capability_cannot_be_written() {
        let directory = tempfile::tempdir().unwrap();
        let clipboard = directory.path().join("clipboard");
        std::fs::create_dir_all(clipboard.join("clipboard-takeover-capability-v1")).unwrap();
        std::fs::write(clipboard.join("clipboard_history.sqlite3"), b"legacy").unwrap();

        let error = ensure_legacy_service_capabilities(directory.path()).unwrap_err();

        assert!(error.starts_with("写入剪贴板接管能力标记失败："));
    }
}
