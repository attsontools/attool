use super::*;
use crate::plugin::package::{extract_package, InspectedPackage};
use std::io::{self, Read};
use tempfile::TempDir;

// '_' cannot occur in a signed app ID. A new digest invalidates stale frame routes.
pub(crate) fn identity(key: &str) -> Option<(&str, &str)> {
    let (digest, id) = key.strip_prefix("dev_")?.split_once('_')?;
    (digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()) && !id.is_empty())
        .then_some((digest, id))
}

pub(crate) fn manifest_id(key: &str) -> &str {
    identity(key).map_or(key, |(_, id)| id)
}

fn instance_id(digest: &str, id: &str) -> String {
    format!("dev_{digest}_{id}")
}

pub(crate) struct DevelopmentBuild {
    pub package: InspectedPackage,
    pub digest: String,
    staging: TempDir,
}

fn io_error(error: io::Error) -> InstallError {
    InstallError::new("DEVELOPMENT_IO_FAILED", format!("无法暂存开发包：{error}"))
}

fn invalid() -> InstallError {
    InstallError::new("DEVELOPMENT_UNAVAILABLE", "开发者模式已关闭或开发包已变更")
}

fn installed(
    package: InspectedPackage,
    digest: &str,
    root: &Path,
    installed_at: String,
) -> InstalledPlugin {
    InstalledPlugin {
        app_id: instance_id(digest, &package.app_id),
        name: package.name,
        version: package.version,
        publisher_id: package.publisher_id,
        publisher_name: package.publisher_name,
        publisher_key_id: package.publisher_key_id,
        entry: package.entry,
        windows: package.windows,
        permissions: package.permissions,
        native_service: package.native_service,
        enabled: true,
        installed_at,
        files: package.files,
        root: root.join("development").join(digest),
    }
}

impl PluginStore {
    pub(crate) fn disable_legacy_test_packages(&self) -> Result<(), InstallError> {
        self.connection()?
            .execute(
                "UPDATE installed_plugins SET enabled=0
             WHERE enabled=1 AND publisher_key_id IN ('attool-p0-test','attson-image-test')",
                [],
            )
            .map_err(registry_write_error)?;
        Ok(())
    }

    pub(crate) fn developer_mode(&self) -> Result<bool, InstallError> {
        self.connection()?
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM developer_settings WHERE enabled=1)",
                [],
                |row| row.get(0),
            )
            .map_err(registry_read_error)
    }

    pub(crate) fn set_developer_mode(&self, enabled: bool) -> Result<(), InstallError> {
        self.connection()?
            .execute(
                "INSERT OR REPLACE INTO developer_settings VALUES (1, ?1)",
                [enabled],
            )
            .map_err(registry_write_error)?;
        Ok(())
    }

    pub(super) fn development_apps(
        &self,
        db: &Connection,
    ) -> Result<Vec<InstalledPlugin>, InstallError> {
        let mut stmt = db
            .prepare(
                "SELECT digest, package, installed_at FROM development_builds
            WHERE active=1 AND EXISTS (SELECT 1 FROM developer_settings WHERE enabled=1)
            ORDER BY app_id",
            )
            .map_err(registry_read_error)?;
        let mut rows = stmt.query([]).map_err(registry_read_error)?;
        let mut apps = Vec::new();
        while let Some(row) = rows.next().map_err(registry_read_error)? {
            let digest: String = row.get(0).map_err(registry_read_error)?;
            let json: String = row.get(1).map_err(registry_read_error)?;
            let package = serde_json::from_str(&json).map_err(|_| invalid())?;
            apps.push(installed(
                package,
                &digest,
                &self.root,
                row.get(2).map_err(registry_read_error)?,
            ));
        }
        Ok(apps)
    }

    pub(crate) fn stage_development(
        &self,
        path: &Path,
        keys: &HashMap<String, VerifyingKey>,
    ) -> Result<DevelopmentBuild, InstallError> {
        if !self.developer_mode()? {
            return Err(invalid());
        }
        let dir = self.root.join("development");
        fs::create_dir_all(&dir).map_err(io_error)?;
        let staging = tempfile::tempdir_in(dir).map_err(io_error)?;
        let copy = staging.path().join("selected.atpkg");
        const LIMIT: u64 = 256 * 1024 * 1024;
        let input = fs::File::open(path).map_err(io_error)?;
        if !input.metadata().map_err(io_error)?.is_file()
            || io::copy(
                &mut input.take(LIMIT + 1),
                &mut fs::File::create(&copy).map_err(io_error)?,
            )
            .map_err(io_error)?
                > LIMIT
        {
            return Err(InstallError::new(
                "DEVELOPMENT_PACKAGE_INVALID",
                "请选择不超过 256 MiB 的本地应用包",
            ));
        }
        let mut hash = Sha256::new();
        io::copy(&mut fs::File::open(&copy).map_err(io_error)?, &mut hash).map_err(io_error)?;
        let digest = hex::encode(hash.finalize());
        let mut env = HostEnvironment::current("2.0.0");
        env.development = true;
        let package = extract_package(&copy, &staging.path().join("payload"), &env, keys)?;
        fs::remove_file(copy).map_err(io_error)?;
        if self.find(&instance_id(&digest, &package.app_id))?.is_some() {
            return Err(InstallError::new(
                "DEVELOPMENT_UNCHANGED",
                "已安装相同内容的开发包",
            ));
        }
        Ok(DevelopmentBuild {
            package,
            digest,
            staging,
        })
    }

    pub(crate) fn activate_development(
        &self,
        build: DevelopmentBuild,
    ) -> Result<InstalledPlugin, InstallError> {
        if !self.developer_mode()? {
            return Err(invalid());
        }
        let DevelopmentBuild {
            package,
            digest,
            staging,
        } = build;
        let id = &package.app_id;
        let key = instance_id(&digest, id);
        let now = Utc::now().to_rfc3339();
        let json = serde_json::to_string(&package).map_err(|_| invalid())?;
        let mut db = self.connection()?;
        let tx = db.transaction().map_err(registry_write_error)?;
        let current: Option<String> = tx
            .query_row(
                "SELECT digest FROM development_builds WHERE active=1 AND app_id=?1",
                [id],
                |row| row.get(0),
            )
            .optional()
            .map_err(registry_read_error)?;
        if current.as_ref() == Some(&digest) {
            return Err(invalid());
        }
        let root = self.root.join("development").join(&digest);
        if root.exists() {
            fs::remove_dir_all(&root).map_err(io_error)?;
        }
        fs::rename(staging.path().join("payload"), &root).map_err(io_error)?;
        let mut removed = Vec::new();
        {
            let mut stmt = tx
                .prepare(
                    "DELETE FROM development_builds WHERE app_id=?1 AND (confirmed=0 OR digest=?2)
                 RETURNING digest",
                )
                .map_err(registry_write_error)?;
            let rows = stmt
                .query_map(params![id, digest], |row| row.get::<_, String>(0))
                .map_err(registry_write_error)?;
            for row in rows {
                removed.push(row.map_err(registry_write_error)?);
            }
        }
        tx.execute(
            "UPDATE development_builds SET active=0 WHERE app_id=?1",
            [id],
        )
        .map_err(registry_write_error)?;
        tx.execute(
            "INSERT INTO development_builds VALUES (?1,?2,?3,?4,1,0)",
            params![id, digest, json, now],
        )
        .map_err(registry_write_error)?;
        insert_history(
            &tx,
            &key,
            if current.is_some() {
                "update"
            } else {
                "install"
            },
            &package.version,
            &now,
            &["verify", "activate"],
        )?;
        tx.commit().map_err(registry_write_error)?;
        for d in removed {
            if d != digest {
                self.remove_build(&d);
            }
        }
        Ok(installed(package, &digest, &self.root, now))
    }

    fn remove_build(&self, digest: &str) {
        if digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            if let Err(error) = fs::remove_dir_all(self.root.join("development").join(digest)) {
                eprintln!("Cannot clean up development build {digest}: {error}");
            }
        }
    }
}

impl PluginStore {
    pub(crate) fn confirm_development(
        &self,
        key: &str,
        version: &str,
    ) -> Result<bool, InstallError> {
        let (digest, id) = identity(key).ok_or_else(invalid)?;
        let mut db = self.connection()?;
        let tx = db.transaction().map_err(registry_write_error)?;
        let changed = tx
            .execute(
                "UPDATE development_builds SET confirmed=1
             WHERE app_id=?1 AND digest=?2 AND active=1 AND confirmed=0
             AND json_extract(package,'$.version')=?3",
                params![id, digest, version],
            )
            .map_err(registry_write_error)?;
        if changed == 0 {
            return Ok(false);
        }
        let old: Option<String> = tx
            .query_row(
                "DELETE FROM development_builds WHERE app_id=?1 AND active=0 RETURNING digest",
                [id],
                |r| r.get(0),
            )
            .optional()
            .map_err(registry_write_error)?;
        tx.commit().map_err(registry_write_error)?;
        if let Some(d) = old {
            self.remove_build(&d);
        }
        Ok(true)
    }

    pub(crate) fn rollback_development(
        &self,
        key: &str,
        version: &str,
    ) -> Result<Option<InstalledPlugin>, InstallError> {
        let (digest, id) = identity(key).ok_or_else(invalid)?;
        let mut db = self.connection()?;
        let tx = db.transaction().map_err(registry_write_error)?;
        let previous: Option<String> = tx.query_row(
            "SELECT digest FROM development_builds WHERE app_id=?1 AND active=0 AND confirmed=1",
            [id],|r| r.get(0),
        ).optional().map_err(registry_read_error)?;
        let Some(previous) = previous else {
            return Ok(None);
        };
        let removed = tx
            .execute(
                "DELETE FROM development_builds WHERE app_id=?1 AND digest=?2 AND active=1
             AND confirmed=0 AND json_extract(package,'$.version')=?3",
                params![id, digest, version],
            )
            .map_err(registry_write_error)?;
        if removed == 0 {
            return Ok(None);
        }
        tx.execute(
            "UPDATE development_builds SET active=1 WHERE digest=?1",
            [&previous],
        )
        .map_err(registry_write_error)?;
        insert_history(
            &tx,
            key,
            "rollback",
            version,
            &Utc::now().to_rfc3339(),
            &["rollback"],
        )?;
        tx.commit().map_err(registry_write_error)?;
        self.remove_build(digest);
        self.find(&instance_id(&previous, id))
    }

    pub(crate) fn uninstall_development(&self, key: &str) -> Result<(), InstallError> {
        let (_, id) = identity(key).ok_or_else(invalid)?;
        let app = self.find(key)?.ok_or_else(invalid)?;
        let mut db = self.connection()?;
        let tx = db.transaction().map_err(registry_write_error)?;
        let digests = {
            let mut stmt = tx
                .prepare("DELETE FROM development_builds WHERE app_id=?1 RETURNING digest")
                .map_err(registry_write_error)?;
            let rows = stmt
                .query_map([id], |row| row.get::<_, String>(0))
                .map_err(registry_write_error)?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(registry_write_error)?
        };
        insert_history(
            &tx,
            key,
            "uninstall",
            &app.version,
            &Utc::now().to_rfc3339(),
            &["uninstall"],
        )?;
        tx.commit().map_err(registry_write_error)?;
        for d in digests {
            self.remove_build(&d);
        }
        Ok(())
    }
}
