use super::*;
use base64::Engine;
use ed25519_dalek::VerifyingKey;
use tempfile::{tempdir, TempDir};

use crate::plugin::package::HostEnvironment;

const APP: &str = "com.attson.image";
const BASE: &str = "0.1.0-alpha.2";
const NEXT: &str = "0.1.0-alpha.3";
const SHORTCUT: &str = "CommandOrControl+Shift+I";

struct QuietSink;

impl NativeServiceEventSink for QuietSink {
    fn emit(&self, _: &str, _: &str, _: u64, _: Value) {}
}

struct ProductionImage {
    runtime: NativeServiceRuntime,
    store: PluginStore,
    keys: HashMap<String, VerifyingKey>,
    package: PathBuf,
    directory: TempDir,
}

impl ProductionImage {
    fn install() -> Self {
        let package = PathBuf::from(
            std::env::var("ATIMAGE_TEST_PACKAGE").expect("ATIMAGE_TEST_PACKAGE is required"),
        );
        let encoded = std::env::var("ATIMAGE_TEST_PUBLIC_KEY")
            .expect("ATIMAGE_TEST_PUBLIC_KEY must be the public production key");
        let bytes: [u8; 32] = base64::engine::general_purpose::STANDARD
            .decode(encoded.trim())
            .unwrap()
            .try_into()
            .unwrap();
        assert_eq!(
            hex::encode(Sha256::digest(bytes)),
            "734a7c6d7f3e4b03753890359c2247f8c77a2f3a7237cf92305372e98c981031"
        );
        let keys = HashMap::from([(
            "attson-image-2026-01".into(),
            VerifyingKey::from_bytes(&bytes).unwrap(),
        )]);
        let directory = tempdir().unwrap();
        let store = PluginStore::open(directory.path().join("plugins")).unwrap();
        let installed = store
            .install(&package, &HostEnvironment::current("2.0.0"), &keys)
            .unwrap();
        assert_eq!(installed.app_id, APP);
        assert_eq!(installed.version, BASE);
        assert_eq!(installed.publisher_key_id, "attson-image-2026-01");
        assert_eq!(installed.native_service.unwrap().lifecycle, "background");
        let runtime = NativeServiceRuntime::with_event_sink(
            store.clone(),
            directory.path().to_path_buf(),
            Arc::new(QuietSink),
        );
        Self {
            runtime,
            store,
            keys,
            package,
            directory,
        }
    }

    fn data(&self) -> PathBuf {
        self.directory.path().join("native-services").join(APP)
    }

    async fn start(&self, version: &str) -> u64 {
        let outcomes = self.runtime.start_background_services().await;
        assert_eq!(outcomes.len(), 1);
        assert_eq!(outcomes[0].0, APP);
        assert!(outcomes[0].1.is_ok(), "{:?}", outcomes[0].1);
        let endpoint = read_endpoint(&self.data().join("service.endpoint.json")).unwrap();
        assert_eq!(endpoint.service_version, version);
        let (plugin, generation, _) = self
            .runtime
            .image_context("com.attson.image", None)
            .unwrap();
        assert_eq!(plugin.version, version);
        generation
    }

    async fn request(&self, method: &str, params: Value) -> Value {
        let result = self
            .runtime
            .image_request(
                "com.attson.image",
                "production-test-frame",
                method,
                params,
                || true,
            )
            .await
            .unwrap();
        assert!(!result
            .to_string()
            .contains(self.directory.path().to_str().unwrap()));
        result
    }

    fn select(&self, kind: &str, path: &Path) -> String {
        let (_, generation, _) = self
            .runtime
            .image_context("com.attson.image", None)
            .unwrap();
        self.runtime
            .image_selections
            .lock()
            .unwrap()
            .issue(
                crate::plugin::image_selection::SelectionScope {
                    frame: "production-test-frame".into(),
                    generation,
                },
                kind,
                vec![path.to_path_buf()],
            )
            .unwrap()
            .remove(0)
    }

    async fn set_shortcut(&self) {
        self.request("image.capture.shortcut.set", json!({"shortcut": SHORTCUT}))
            .await;
        self.assert_shortcut().await;
    }

    async fn assert_shortcut(&self) {
        let state = self.request("image.capture.shortcut.get", json!({})).await;
        assert_eq!(state["shortcut"], SHORTCUT);
    }

    async fn activate_upgrade(&self, operation: &str) -> InstalledPlugin {
        let package = std::env::var("ATIMAGE_TEST_UPGRADE_PACKAGE")
            .expect("ATIMAGE_TEST_UPGRADE_PACKAGE is required");
        let prepared = self
            .store
            .prepare_upgrade(
                Path::new(&package),
                &HostEnvironment::current("2.0.0"),
                &self.keys,
                operation,
            )
            .unwrap();
        assert_eq!(prepared.package.version, NEXT);
        self.store.read_prepared_entry(&prepared, None).unwrap();
        self.store
            .mark_pending_upgrade(&prepared, operation, "production-image-correlation")
            .unwrap();
        let pending = self.store.version_state(APP).unwrap();
        assert_eq!(pending.current_version, BASE);
        assert_eq!(pending.pending_version.as_deref(), Some(NEXT));
        let old_pid = read_service_lease(&self.data().join("service.lock"))
            .unwrap()
            .pid;
        self.runtime.disconnect_for_replacement(APP).await.unwrap();
        assert!(!SystemExternalServiceProcessControl
            .is_running(old_pid)
            .unwrap());
        let installed = self
            .store
            .activate_prepared_upgrade(prepared, operation, "production-image-correlation")
            .unwrap();
        let active = self.store.version_state(APP).unwrap();
        assert_eq!(active.current_version, NEXT);
        assert_eq!(active.previous_version.as_deref(), Some(BASE));
        assert_eq!(active.pending_version, None);
        assert!(active.awaiting_launch);
        installed
    }
}

impl Drop for ProductionImage {
    fn drop(&mut self) {
        self.runtime.set_recovery_suppressed(APP, true);
        if let Ok(mut clients) = self.runtime.clients.lock() {
            if let Some(mut connected) = clients.remove(APP) {
                if let Some(process) = connected.process.as_mut() {
                    let _ = process.terminate();
                }
            }
        }
    }
}

#[tokio::test]
#[ignore = "requires the public production-signed alpha.2 package and public key"]
async fn production_image_retains_owned_settings_across_disable_and_reinstall() {
    let image = ProductionImage::install();
    let generation = image.start(BASE).await;
    image.set_shortcut().await;
    image.runtime.revoke_image_frame("production-test-frame");
    assert_eq!(image.start(BASE).await, generation);
    image.assert_shortcut().await;
    let pid = read_service_lease(&image.data().join("service.lock"))
        .unwrap()
        .pid;

    image.runtime.disconnect(APP).await.unwrap();
    image.store.set_enabled(APP, false).unwrap();
    assert!(!SystemExternalServiceProcessControl.is_running(pid).unwrap());
    assert!(!image.runtime.accepts_live_connection(APP, BASE, generation));
    assert!(image.runtime.start_background_services().await.is_empty());
    assert_eq!(
        image.runtime.connect(APP).await.unwrap_err().code,
        "NATIVE_SERVICE_PLUGIN_DISABLED"
    );
    image.runtime.set_recovery_suppressed(APP, true);

    image.store.set_enabled(APP, true).unwrap();
    assert!(image.start(BASE).await > generation);
    image.assert_shortcut().await;
    let saved = std::fs::read(image.data().join("settings.json")).unwrap();
    image.runtime.disconnect(APP).await.unwrap();
    image.store.uninstall(APP, false).unwrap();
    assert!(image.store.list().unwrap().is_empty());
    assert_eq!(
        std::fs::read(image.data().join("settings.json")).unwrap(),
        saved
    );
    assert!(image.runtime.start_background_services().await.is_empty());

    image
        .store
        .install(
            &image.package,
            &HostEnvironment::current("2.0.0"),
            &image.keys,
        )
        .unwrap();
    image.start(BASE).await;
    image.assert_shortcut().await;
    image.runtime.disconnect(APP).await.unwrap();
}

#[tokio::test]
#[ignore = "requires the public production-signed alpha.2 package and public key"]
async fn production_image_processes_selected_files_with_its_packaged_ocr() {
    let image = ProductionImage::install();
    image.start(BASE).await;
    let input = image.directory.path().join("selected.png");
    let output = image.directory.path().join("selected-output");
    std::fs::create_dir(&output).unwrap();
    image::RgbImage::from_pixel(320, 128, image::Rgb([255, 255, 255]))
        .save(&input)
        .unwrap();

    let token = image.select("file", &input);
    let directory_token = image.select("directory", &output);
    let result = image
        .request(
            "image.compress",
            json!({
                "inputTokens": [token], "outputToken": directory_token, "quality": 80
            }),
        )
        .await;
    assert_eq!(result["failed"], json!([]));
    assert_eq!(result["succeeded"].as_array().unwrap().len(), 1);
    assert_eq!(result["succeeded"][0]["inputToken"], token);
    let compressed = output.join(result["succeeded"][0]["outputName"].as_str().unwrap());
    assert_eq!(image::open(compressed).unwrap().width(), 320);
    assert!(image
        .runtime
        .image_request(
            "com.attson.image",
            "production-test-frame",
            "image.exif.read",
            json!({"inputToken": token}),
            || true
        )
        .await
        .is_err());

    let result = image
        .request(
            "image.convert",
            json!({
                "inputTokens": [image.select("file", &input)],
                "outputToken": image.select("directory", &output),
                "targetFormat": "webp", "quality": 80
            }),
        )
        .await;
    assert_eq!(result["failed"], json!([]));
    let converted = output.join(result["succeeded"][0]["outputName"].as_str().unwrap());
    assert_eq!(
        image::guess_format(&std::fs::read(converted).unwrap()).unwrap(),
        image::ImageFormat::WebP
    );

    let preview = image
        .request(
            "image.file.preview",
            json!({"inputToken": image.select("file", &input)}),
        )
        .await;
    assert_eq!(preview["mime"], "image/png");
    assert_eq!(preview["width"], 320);
    assert!(preview["resourceId"].is_string());
    for languages in ["eng", "chi_sim", "eng+jpn", "eng+chi_sim", "eng+chi_tra"] {
        let recognized = image
            .request(
                "image.ocr.run",
                json!({
                    "inputToken": image.select("file", &input), "languages": languages
                }),
            )
            .await;
        assert_eq!(recognized["text"], "");
    }

    let stale = image.select("file", &input);
    image.runtime.revoke_image_frame("production-test-frame");
    assert_eq!(
        image
            .runtime
            .image_request(
                "com.attson.image",
                "production-test-frame",
                "image.file.preview",
                json!({"inputToken": stale}),
                || true
            )
            .await
            .unwrap_err()
            .code,
        "IMAGE_SELECTION_INVALID"
    );
    image.runtime.disconnect(APP).await.unwrap();
}

#[tokio::test]
#[ignore = "requires the public production-signed alpha.2 and alpha.3 packages and public key"]
async fn production_image_recovers_from_failed_upgrade_and_confirms_retry() {
    let image = ProductionImage::install();
    let old_generation = image.start(BASE).await;
    image.set_shortcut().await;
    let stale_token = image.select("file", &image.package);
    let next = image
        .activate_upgrade("production-image-failed-launch")
        .await;
    assert!(!image
        .runtime
        .accepts_live_connection(APP, BASE, old_generation));
    let executable = next.root.join(&next.native_service.unwrap().entry);
    std::fs::write(&executable, b"corrupt temporary installed service").unwrap();
    let error = image
        .runtime
        .connect_observed(APP, false)
        .await
        .unwrap_err();
    assert_eq!(error.code, "NATIVE_SERVICE_BINARY_HASH_MISMATCH");
    assert!(!image.runtime.is_connected(APP));
    let statuses = image.runtime.statuses().unwrap();
    let failed = statuses.iter().find(|status| status.app_id == APP).unwrap();
    assert_eq!(failed.state, "unavailable");
    assert_eq!(
        failed.error_code.as_deref(),
        Some("NATIVE_SERVICE_BINARY_HASH_MISMATCH")
    );
    assert!(failed
        .correlation_id
        .as_ref()
        .is_some_and(|id| !id.is_empty()));

    let rollback = image
        .store
        .rollback_current_launch(APP, NEXT)
        .unwrap()
        .unwrap();
    assert_eq!(rollback.installed.version, BASE);
    assert_eq!(rollback.operation_id, "production-image-failed-launch");
    assert!(!next.root.exists());
    assert!(!image.store.version_state(APP).unwrap().awaiting_launch);
    let history = image.store.history().unwrap();
    let rollback_history = history
        .iter()
        .find(|entry| entry.action == "rollback")
        .unwrap();
    assert_eq!(rollback_history.result, "rolled-back");
    assert_eq!(
        rollback_history.correlation_id.as_deref(),
        Some("production-image-correlation")
    );
    assert!(image.start(BASE).await > old_generation);
    image.assert_shortcut().await;
    assert_eq!(
        image
            .runtime
            .image_request(
                "com.attson.image",
                "production-test-frame",
                "image.file.preview",
                json!({"inputToken": stale_token}),
                || true
            )
            .await
            .unwrap_err()
            .code,
        "IMAGE_SELECTION_INVALID"
    );

    image.activate_upgrade("production-image-retry").await;
    image.start(NEXT).await;
    image.assert_shortcut().await;
    assert!(image.store.confirm_current_launch(APP, NEXT).unwrap());
    let state = image.store.version_state(APP).unwrap();
    assert_eq!(state.current_version, NEXT);
    assert_eq!(state.previous_version.as_deref(), Some(BASE));
    assert!(!state.awaiting_launch);
    assert!(image
        .store
        .rollback_current_launch(APP, NEXT)
        .unwrap()
        .is_none());
    image.runtime.disconnect(APP).await.unwrap();
}
