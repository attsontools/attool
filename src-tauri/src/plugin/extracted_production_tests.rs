use super::*;
use base64::Engine;
use ed25519_dalek::VerifyingKey;
use tempfile::{tempdir, TempDir};

use crate::plugin::{catalog::CatalogVerifier, package::HostEnvironment};

const BASE: &str = "0.1.0-alpha.1";
const NEXT: &str = "0.1.0-alpha.2";

#[derive(Default)]
struct RecordingSink(Mutex<Vec<Value>>);
impl NativeServiceEventSink for RecordingSink {
    fn emit(&self, _: &str, _: &str, _: u64, event: Value) {
        self.0.lock().unwrap().push(event);
    }
}

struct Application {
    app_id: String,
    base_version: &'static str,
    next_version: &'static str,
    runtime: NativeServiceRuntime,
    store: PluginStore,
    keys: HashMap<String, VerifyingKey>,
    baseline: PathBuf,
    candidate: PathBuf,
    directory: TempDir,
    events: Arc<RecordingSink>,
    catalog: crate::plugin::catalog::PluginCatalog,
}

impl Application {
    fn install(slug: &str) -> Self {
        let prefix = match slug {
            "network" => "ATNETWORK",
            "ai" => "ATAI",
            "template" => "ATTEMPLATE",
            _ => panic!("unknown app"),
        };
        let (base_version, next_version) = if slug == "template" {
            ("0.1.0-alpha.7", "0.1.0-alpha.8")
        } else {
            (BASE, NEXT)
        };
        let baseline = PathBuf::from(std::env::var(format!("{prefix}_TEST_PACKAGE")).unwrap());
        let candidate =
            PathBuf::from(std::env::var(format!("{prefix}_TEST_UPGRADE_PACKAGE")).unwrap());
        let root_key = std::env::var("ATTOOL_PRODUCTION_ROOT_PUBLIC_KEY").unwrap();
        let verified = CatalogVerifier::from_base64(&root_key)
            .unwrap()
            .verify(
                include_str!("../../../catalog/v1/root.json"),
                include_str!("../../../catalog/v1/root.json.sig"),
                include_str!("../../../catalog/v1/catalog.json"),
                include_str!("../../../catalog/v1/catalog.json.sig"),
                Utc::now(),
                0,
                0,
                true,
            )
            .unwrap();
        let publisher = verified
            .root
            .publishers
            .iter()
            .find(|publisher| publisher.publisher_id == "com.attson")
            .unwrap();
        let key_id = format!("attson-{slug}-2026-01");
        let key = publisher
            .keys
            .iter()
            .find(|key| key.key_id == key_id)
            .unwrap();
        let bytes: [u8; 32] = base64::engine::general_purpose::STANDARD
            .decode(&key.public_key)
            .unwrap()
            .try_into()
            .unwrap();
        let keys = HashMap::from([(key_id.clone(), VerifyingKey::from_bytes(&bytes).unwrap())]);
        let directory = tempdir().unwrap();
        // Only controlled fixtures are used; production legacy directories are never inspected.
        for legacy in ["ai", "ai-attachments", "ecommerce"] {
            std::fs::create_dir(directory.path().join(legacy)).unwrap();
            std::fs::write(
                directory.path().join(legacy).join("untouched-fixture"),
                b"legacy sentinel",
            )
            .unwrap();
        }
        let store = PluginStore::open(directory.path().join("plugins")).unwrap();
        let installed = store
            .install(&baseline, &HostEnvironment::current("2.0.0"), &keys)
            .unwrap();
        let app_id = format!("com.attson.{slug}");
        assert_eq!(installed.app_id, app_id);
        assert_eq!(installed.version, base_version);
        assert_eq!(installed.publisher_key_id, key_id);
        if slug == "ai" {
            assert_eq!(
                installed.native_service.as_ref().unwrap().lifecycle,
                "background"
            );
        }
        let events = Arc::new(RecordingSink::default());
        let runtime = NativeServiceRuntime::with_event_sink(
            store.clone(),
            directory.path().to_path_buf(),
            events.clone(),
        );
        Self {
            app_id,
            base_version,
            next_version,
            runtime,
            store,
            keys,
            baseline,
            candidate,
            directory,
            events,
            catalog: verified.catalog,
        }
    }

    fn data(&self) -> PathBuf {
        self.directory
            .path()
            .join("native-services")
            .join(&self.app_id)
    }

    async fn start(&self, version: &str) {
        self.runtime.connect(&self.app_id).await.unwrap();
        let endpoint = read_endpoint(&self.data().join("service.endpoint.json")).unwrap();
        assert_eq!(endpoint.service_version, version);
    }

    async fn call(&self, method: &str, params: Value) -> Value {
        let result = self
            .runtime
            .request(&self.app_id, method, params)
            .await
            .unwrap_or_else(|error| panic!("{method}: {error:?}"));
        assert!(!result
            .to_string()
            .contains(self.directory.path().to_str().unwrap()));
        result
    }

    async fn seed(&self) {
        match self.app_id.as_str() {
            "com.attson.template" => {
                self.call(
                    "template.settings.update",
                    json!({"key":"propsCollapsed","value":"1"}),
                )
                .await;
                self.call("template.templates.save", json!({"project": {
                    "id":"production-project", "name":"Production lifecycle", "canvasWidth":64, "canvasHeight":64,
                    "layers":[], "assets":[], "sourcePsdPath":null, "previewPath":null,
                    "createdAt":"2026-12-02T00:00:00Z", "updatedAt":"2026-12-02T00:00:00Z"
                }})).await;
                let image = self.directory.path().join("lifecycle-asset.png");
                image::RgbaImage::from_pixel(2, 3, image::Rgba([4, 5, 6, 255]))
                    .save(&image)
                    .unwrap();
                self.call(
                    "template.assets.save",
                    json!({"name":"Lifecycle asset","mimeType":"image/png","bytes":std::fs::read(image).unwrap()}),
                )
                .await;
            }
            "com.attson.ai" => {
                self.call(
                    "ai.sessions.create",
                    json!({"title":"Production lifecycle","modelId":null}),
                )
                .await;
            }
            _ => {}
        }
    }

    async fn probe(&self) {
        match self.app_id.as_str() {
            "com.attson.network" => {
                let dns = self
                    .call("network.dns.resolve", json!({"host":"localhost"}))
                    .await;
                assert!(dns["v4"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|ip| ip == "127.0.0.1"));
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let ports = self.call("network.ports.check", json!({"host":"127.0.0.1","ports":listener.local_addr().unwrap().port().to_string(),"timeoutMs":500})).await;
                assert_eq!(ports["results"][0]["status"], "open");
                let ping = self
                    .call(
                        "network.ping",
                        json!({"host":"127.0.0.1","count":1,"timeoutSeconds":1}),
                    )
                    .await;
                assert_eq!(ping["received"], 1);
            }
            "com.attson.template" => {
                assert_eq!(
                    self.call("template.settings.get", json!({"key":"propsCollapsed"}))
                        .await["value"],
                    "1"
                );
                let project = self
                    .call(
                        "template.templates.load",
                        json!({"id":"production-project"}),
                    )
                    .await;
                assert_eq!(project["name"], "Production lifecycle");
                let assets = self.call("template.assets.list", json!({})).await;
                let asset = assets
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|asset| asset["name"] == "Lifecycle asset")
                    .unwrap();
                assert_eq!(asset["width"], 2);
                assert_eq!(asset["height"], 3);
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(
                        asset["dataUrl"]
                            .as_str()
                            .unwrap()
                            .strip_prefix("data:image/png;base64,")
                            .unwrap(),
                    )
                    .unwrap();
                let image = image::load_from_memory(&bytes).unwrap().to_rgba8();
                assert_eq!(image.get_pixel(1, 2).0, [4, 5, 6, 255]);
            }
            "com.attson.ai" => {
                let sessions = self
                    .call("ai.sessions.list", json!({"search":"Production lifecycle"}))
                    .await;
                assert_eq!(sessions.as_array().unwrap().len(), 1);
                assert_eq!(sessions[0]["title"], "Production lifecycle");
            }
            _ => unreachable!(),
        }
        for legacy in ["ai", "ai-attachments", "ecommerce"] {
            let root = self.directory.path().join(legacy);
            assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
            assert_eq!(
                std::fs::read(root.join("untouched-fixture")).unwrap(),
                b"legacy sentinel"
            );
        }
    }

    async fn upgrade(&self, operation: &str) -> InstalledPlugin {
        let prepared = self
            .store
            .prepare_upgrade(
                &self.candidate,
                &HostEnvironment::current("2.0.0"),
                &self.keys,
                operation,
            )
            .unwrap();
        assert_eq!(prepared.package.version, self.next_version);
        self.store.read_prepared_entry(&prepared, None).unwrap();
        self.store
            .mark_pending_upgrade(&prepared, operation, "production-extraction")
            .unwrap();
        self.runtime
            .disconnect_for_replacement(&self.app_id)
            .await
            .unwrap();
        self.store
            .activate_prepared_upgrade(prepared, operation, "production-extraction")
            .unwrap()
    }

    fn verify_catalog_candidate(&self) {
        let release = &self
            .catalog
            .apps
            .iter()
            .find(|app| app.app_id == self.app_id)
            .expect("replacement must be published in the production Catalog")
            .channels
            .stable;
        assert_eq!(release.version, self.next_version);
        let artifact = release
            .artifacts
            .iter()
            .find(|artifact| {
                serde_json::to_value(artifact.os).unwrap() == std::env::consts::OS
                    && serde_json::to_value(artifact.arch).unwrap() == std::env::consts::ARCH
            })
            .unwrap();
        let bytes = std::fs::read(&self.candidate).unwrap();
        assert_eq!(bytes.len() as u64, artifact.size);
        assert_eq!(hex::encode(Sha256::digest(&bytes)), artifact.sha256);
        assert_eq!(
            self.candidate.file_name().unwrap().to_str().unwrap(),
            artifact.file_name
        );
        assert!(artifact
            .url
            .ends_with(&format!("/v{}/{}", self.next_version, artifact.file_name)));
    }
}

impl Drop for Application {
    fn drop(&mut self) {
        self.runtime.set_recovery_suppressed(&self.app_id, true);
        if let Ok(mut clients) = self.runtime.clients.lock() {
            if let Some(mut connected) = clients.remove(&self.app_id) {
                if let Some(process) = connected.process.as_mut() {
                    let _ = process.terminate();
                }
            }
        }
    }
}

async fn lifecycle(slug: &str) {
    let app = Application::install(slug);
    app.verify_catalog_candidate();
    app.start(app.base_version).await;
    app.seed().await;
    app.probe().await;
    let pid = read_service_lease(&app.data().join("service.lock"))
        .unwrap()
        .pid;
    app.runtime.disconnect(&app.app_id).await.unwrap();
    app.store.set_enabled(&app.app_id, false).unwrap();
    assert!(!SystemExternalServiceProcessControl.is_running(pid).unwrap());
    assert_eq!(
        app.runtime.connect(&app.app_id).await.unwrap_err().code,
        "NATIVE_SERVICE_PLUGIN_DISABLED"
    );
    app.store.set_enabled(&app.app_id, true).unwrap();
    app.start(app.base_version).await;
    app.probe().await;
    let failed = app.upgrade("extraction-failed-launch").await;
    let executable = failed.root.join(failed.native_service.unwrap().entry);
    std::fs::write(executable, b"controlled corrupt installed service").unwrap();
    assert_eq!(
        app.runtime
            .connect_observed(&app.app_id, false)
            .await
            .unwrap_err()
            .code,
        "NATIVE_SERVICE_BINARY_HASH_MISMATCH"
    );
    let rollback = app
        .store
        .rollback_current_launch(&app.app_id, app.next_version)
        .unwrap()
        .unwrap();
    assert_eq!(rollback.installed.version, app.base_version);
    app.start(app.base_version).await;
    app.probe().await;
    app.upgrade("extraction-successful-retry").await;
    app.start(app.next_version).await;
    app.probe().await;
    assert!(app
        .store
        .confirm_current_launch(&app.app_id, app.next_version)
        .unwrap());
    app.runtime.disconnect(&app.app_id).await.unwrap();
    app.store.uninstall(&app.app_id, false).unwrap();
    assert!(app.store.list().unwrap().is_empty());
    assert!(app.data().exists());
    app.store
        .install(
            &app.candidate,
            &HostEnvironment::current("2.0.0"),
            &app.keys,
        )
        .unwrap();
    app.start(app.next_version).await;
    app.probe().await;
    assert!(app.baseline.is_file());
    app.runtime.disconnect(&app.app_id).await.unwrap();
}

#[tokio::test]
#[ignore = "requires public production packages and Root public key"]
async fn production_extracted_network_lifecycle() {
    lifecycle("network").await;
}

#[tokio::test]
#[ignore = "requires public production packages and Root public key"]
async fn production_extracted_template_lifecycle() {
    lifecycle("template").await;
}

#[tokio::test]
#[ignore = "requires public production packages and Root public key"]
async fn production_extracted_ai_lifecycle() {
    lifecycle("ai").await;
}

#[tokio::test]
#[ignore = "requires public production Network package and Root public key"]
async fn production_extracted_network_diagnostics() {
    let app = Application::install("network");
    app.start(app.base_version).await;
    app.probe().await;
    app.runtime.disconnect(&app.app_id).await.unwrap();
}

struct ProviderStub {
    base: String,
    mode: Arc<std::sync::atomic::AtomicU8>,
    requests: Arc<Mutex<Vec<String>>>,
    task: tokio::task::JoinHandle<()>,
}

impl ProviderStub {
    async fn start() -> Self {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let mode = Arc::new(std::sync::atomic::AtomicU8::new(0));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let state = mode.clone();
        let recorded = requests.clone();
        let task = tokio::spawn(async move {
            let mut children = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let (mut stream, _) = accepted.unwrap();
                        let state = state.clone();
                        let recorded = recorded.clone();
                        children.spawn(async move {
                            let mut bytes = Vec::new();
                            let mut chunk = [0; 4096];
                            let end = loop {
                                let length = stream.read(&mut chunk).await.unwrap();
                                assert_ne!(length, 0);
                                bytes.extend_from_slice(&chunk[..length]);
                                assert!(bytes.len() < 2 * 1024 * 1024);
                                if let Some(index) = bytes.windows(4).position(|s| s == b"\r\n\r\n") {
                                    break index + 4;
                                }
                            };
                            let header = String::from_utf8(bytes[..end].to_vec()).unwrap();
                            let content_length = header.lines().find_map(|line| {
                                let (name, value) = line.split_once(':')?;
                                name.eq_ignore_ascii_case("content-length")
                                    .then(|| value.trim().parse::<usize>().unwrap())
                            }).unwrap_or(0);
                            while bytes.len() < end + content_length {
                                let length = stream.read(&mut chunk).await.unwrap();
                                assert_ne!(length, 0);
                                bytes.extend_from_slice(&chunk[..length]);
                            }
                            let request = String::from_utf8(bytes).unwrap();
                            recorded.lock().unwrap().push(request.clone());
                            if header.starts_with("GET ") {
                                let body = if header.contains("/api/tags") {
                                    r#"{"models":[{"name":"fixture-model"}]}"#
                                } else {
                                    r#"{"data":[{"id":"fixture-model"}]}"#
                                };
                                let response = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
                                stream.write_all(response.as_bytes()).await.unwrap();
                                return;
                            }
                            let body: Value = serde_json::from_str(&request[end..]).unwrap();
                            assert_eq!(body["model"], "fixture-model");
                            assert_eq!(body["stream"], true);
                            assert!(body["messages"].as_array().unwrap().len() >= 1);
                            let mode = state.load(std::sync::atomic::Ordering::SeqCst);
                            if mode == 1 {
                                stream.write_all(b"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
                                return;
                            }
                            let (first, last, content_type) = if header.contains("/anthropic/") {
                                assert!(header.to_lowercase().contains("x-api-key: fixture-only"));
                                assert!(header.to_lowercase().contains("anthropic-version: 2023-06-01"));
                                (
                                    "event: message_start\ndata: {\"message\":{\"usage\":{\"input_tokens\":7}}}\n\nevent: content_block_delta\ndata: {\"delta\":{\"type\":\"text_delta\",\"text\":\"后台\"}}\n\n",
                                    "event: content_block_delta\ndata: {\"delta\":{\"type\":\"text_delta\",\"text\":\"继续\"}}\n\nevent: message_delta\ndata: {\"usage\":{\"output_tokens\":2}}\n\nevent: message_stop\ndata: {}\n\n",
                                    "text/event-stream"
                                )
                            } else if header.contains("/ollama/") {
                                (
                                    "{\"message\":{\"content\":\"后台\"},\"done\":false}\n",
                                    "{\"message\":{\"content\":\"继续\"},\"done\":false}\n{\"done\":true,\"prompt_eval_count\":7,\"eval_count\":2}\n",
                                    "application/x-ndjson"
                                )
                            } else {
                                assert!(header.to_lowercase().contains("authorization: bearer fixture-only"));
                                (
                                    "data: {\"choices\":[{\"delta\":{\"content\":\"后台\"}}]}\n\n",
                                    "data: {\"choices\":[{\"delta\":{\"content\":\"继续\"}}]}\n\ndata: {\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":2}}\n\ndata: [DONE]\n\n",
                                    "text/event-stream"
                                )
                            };
                            let response = format!("HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", first.len() + last.len());
                            if stream.write_all(response.as_bytes()).await.is_err()
                                || stream.write_all(first.as_bytes()).await.is_err() { return; }
                            if mode == 2 {
                                let _ = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut chunk)).await;
                            } else {
                                tokio::time::sleep(Duration::from_millis(500)).await;
                                // Split a multibyte character across network reads.
                                let split = last.find('继').unwrap() + 1;
                                if stream.write_all(&last.as_bytes()[..split]).await.is_ok() {
                                    tokio::time::sleep(Duration::from_millis(40)).await;
                                    let _ = stream.write_all(&last.as_bytes()[split..]).await;
                                }
                            }
                        });
                    }
                    result = children.join_next(), if !children.is_empty() => {
                        result.unwrap().unwrap();
                    }
                }
            }
        });
        Self {
            base,
            mode,
            requests,
            task,
        }
    }

    fn mode(&self, value: u8) {
        self.mode.store(value, std::sync::atomic::Ordering::SeqCst);
    }
}

impl Drop for ProviderStub {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Application {
    async fn wait_message(&self, session: &str, message: &str, expected: &str) -> Value {
        tokio::time::timeout(Duration::from_secs(12), async {
            loop {
                let summary = self.call("ai.sessions.get", json!({"id":session})).await;
                let row = summary["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|row| row["id"] == message)
                    .unwrap();
                if row["status"] == expected {
                    return row.clone();
                }
                if row["status"] != "streaming" {
                    panic!("expected {expected}, got {row}");
                }
                tokio::time::sleep(Duration::from_millis(40)).await;
            }
        })
        .await
        .expect("message did not reach expected status")
    }

    async fn send_message(&self, session: &str) -> String {
        self.call("ai.messages.send", json!({"sessionId":session,"userContent":[{"type":"text","text":"controlled production fixture"}]}))
            .await.as_str().unwrap().to_string()
    }
}

#[tokio::test]
#[ignore = "requires public production AI package and Root public key"]
async fn production_extracted_ai_ollama_streams_and_background_generation() {
    let app = Application::install("ai");
    app.start(app.base_version).await;
    let stub = ProviderStub::start().await;
    for kind in ["ollama"] {
        app.call(
            "ai.providers.upsert",
            json!({"provider":{
                "id":kind,"name":kind,"kind":kind,"baseUrl":format!("{}/{kind}/v1",stub.base),
                "apiKey":"fixture-only","extraJson":"{}","sortOrder":0,"createdAt":1,"updatedAt":1
            }}),
        )
        .await;
        let discovered = app
            .call("ai.providers.models.fetch", json!({"providerId":kind}))
            .await;
        assert!(!discovered.as_array().unwrap().is_empty());
        app.call("ai.models.upsert", json!({"model":{
            "id":kind,"providerId":kind,"modelId":"fixture-model","displayName":"Controlled model",
            "capabilities":"[\"text\"]","temperature":0.2,"maxTokens":16,"sortOrder":0,"createdAt":1,"updatedAt":1
        }})).await;
        let session = app
            .call("ai.sessions.create", json!({"title":kind,"modelId":kind}))
            .await;
        let id = session["id"].as_str().unwrap();
        let message = app.send_message(id).await;
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if app.events.0.lock().unwrap().iter().any(|event| {
                    event["type"] == "ai.message.delta" && event["messageId"] == message
                }) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("no streamed delta from actual packaged provider");
        // No iframe or UI subscriber exists; the service must finish independently.
        tokio::time::sleep(Duration::from_millis(800)).await;
        let row = app.wait_message(id, &message, "done").await;
        let content: Value = serde_json::from_str(row["contentJson"].as_str().unwrap()).unwrap();
        assert_eq!(content[0]["text"], "后台继续");
        assert_eq!(row["promptTokens"], 7);
        assert_eq!(row["completionTokens"], 2);

        stub.mode(2);
        let cancelled = app.send_message(id).await;
        assert_eq!(
            app.call(
                "ai.messages.cancel",
                json!({"assistantMessageId":cancelled})
            )
            .await,
            true
        );
        app.wait_message(id, &cancelled, "cancelled").await;

        stub.mode(1);
        let failed = app.send_message(id).await;
        let error = app.wait_message(id, &failed, "error").await;
        assert_eq!(error["errorMessage"], "AI_PROVIDER_HTTP");
        stub.mode(0);
        let retried = app
            .call("ai.messages.retry", json!({"assistantMessageId":failed}))
            .await;
        app.wait_message(id, retried.as_str().unwrap(), "done")
            .await;

        stub.mode(2);
        let interrupted = app.send_message(id).await;
        app.runtime.disconnect(&app.app_id).await.unwrap();
        app.start(app.base_version).await;
        let recovered = app.wait_message(id, &interrupted, "error").await;
        assert_eq!(recovered["errorMessage"], "AI_STREAM_INTERRUPTED");
        stub.mode(0);
    }
    assert!(stub.requests.lock().unwrap().len() >= 5);
    assert!(
        !stub.task.is_finished(),
        "provider fixture failed an assertion"
    );
    app.runtime.disconnect(&app.app_id).await.unwrap();
}

#[tokio::test]
#[ignore = "requires public production Template package, PSD fixture and Root public key"]
async fn production_extracted_template_psd_batch_and_export() {
    let app = Application::install("template");
    app.start(app.base_version).await;
    let psd = std::env::var("ATTEMPLATE_TEST_PSD").unwrap();
    let mut project = app
        .call("template.psd.import", json!({"sourcePath":psd}))
        .await;
    assert_eq!(project["canvasWidth"], 101);
    assert_eq!(project["canvasHeight"], 55);
    assert!(project["sourcePsdPath"].is_null());
    assert!(project["previewPath"].is_null());
    assert!(!project.to_string().contains(&psd));
    let image_layer = project["layers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|layer| layer["type"] == "image")
        .unwrap()["id"]
        .clone();
    project["name"] = json!("Controlled PSD fixture");
    let saved = app
        .call("template.templates.save", json!({"project":project}))
        .await;
    assert_eq!(saved["name"], "Controlled PSD fixture");
    let green = app.directory.path().join("green.png");
    let blue = app.directory.path().join("blue.png");
    image::RgbaImage::from_pixel(1, 1, image::Rgba([0, 255, 0, 255]))
        .save(&green)
        .unwrap();
    image::RgbaImage::from_pixel(1, 1, image::Rgba([0, 0, 255, 255]))
        .save(&blue)
        .unwrap();
    let imported_asset = app
        .call("template.assets.import", json!({"sourcePath":green}))
        .await;
    assert_eq!(imported_asset["name"], "green.png");
    assert_eq!(imported_asset["width"], 1);
    assert_eq!(imported_asset["height"], 1);
    let saved_asset = app
        .call(
            "template.assets.save",
            json!({"name":"saved-blue.png","mimeType":"image/png","bytes":std::fs::read(&blue).unwrap()}),
        )
        .await;
    let encoded = saved_asset["dataUrl"]
        .as_str()
        .unwrap()
        .strip_prefix("data:image/png;base64,")
        .unwrap();
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .unwrap();
    let asset_image = image::load_from_memory(&decoded).unwrap().to_rgba8();
    assert_eq!(asset_image.get_pixel(0, 0).0, [0, 0, 255, 255]);
    let assets = app.call("template.assets.list", json!({})).await;
    for asset in [&imported_asset, &saved_asset] {
        assert!(assets
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == asset["id"]));
    }
    let registered = app
        .call(
            "template.batch.sources.register",
            json!({"sourcePaths":[green,blue]}),
        )
        .await;
    let rendered = app
        .call(
            "template.batch.run",
            json!({
                "templateId":project["id"],"tasks":[{"layerId":image_layer,"variants":[
                    {"kind":"image","sourceId":registered["sources"][0]["id"]},
                    {"kind":"image","sourceId":registered["sources"][1]["id"]}
                ]}],"mode":"parallel"
            }),
        )
        .await;
    assert_eq!(rendered.as_array().unwrap().len(), 2);
    let exports = app.directory.path().join("selected-exports");
    std::fs::create_dir(&exports).unwrap();
    assert_eq!(
        app.call(
            "template.batch.save",
            json!({"outputIds":[rendered[1]["id"]],"targetDirectory":exports})
        )
        .await,
        1
    );
    let files: Vec<_> = std::fs::read_dir(&exports)
        .unwrap()
        .map(|file| file.unwrap().path())
        .collect();
    assert_eq!(files.len(), 1);
    let output = image::open(&files[0]).unwrap().to_rgba8();
    assert_eq!(output.dimensions(), (101, 55));
    assert_eq!(output.get_pixel(50, 27).0, [0, 0, 255, 255]);
    let other_client = ServiceClient::connect(
        &app.data().join("service.endpoint.json"),
        &app.data(),
        "com.attson.template",
        "controlled-standalone-client",
    )
    .await
    .unwrap();
    let listed = other_client
        .request("template.templates.list", json!({}))
        .await
        .unwrap();
    assert_eq!(listed[0]["name"], "Controlled PSD fixture");
    drop(other_client);
    let renamed = app
        .call(
            "template.templates.rename",
            json!({"id":project["id"],"name":"Renamed PSD fixture"}),
        )
        .await;
    assert_eq!(renamed["name"], "Renamed PSD fixture");
    app.runtime.disconnect(&app.app_id).await.unwrap();
    app.start(app.base_version).await;
    let reopened = app
        .call("template.templates.load", json!({"id":project["id"]}))
        .await;
    assert_eq!(reopened["name"], "Renamed PSD fixture");
    let assets = app.call("template.assets.list", json!({})).await;
    for asset in [&imported_asset, &saved_asset] {
        assert!(assets
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == asset["id"]));
        assert_eq!(
            app.call("template.assets.delete", json!({"assetId":asset["id"]}))
                .await,
            Value::Null
        );
    }
    let remaining = app.call("template.assets.list", json!({})).await;
    assert!(remaining
        .as_array()
        .unwrap()
        .iter()
        .all(|asset| { asset["id"] != imported_asset["id"] && asset["id"] != saved_asset["id"] }));
    assert_eq!(
        app.call("template.templates.delete", json!({"id":project["id"]}))
            .await,
        Value::Null
    );
    assert!(app
        .call("template.templates.list", json!({}))
        .await
        .as_array()
        .unwrap()
        .is_empty());
    assert!(!app.data().join("template-takeover.json").exists());
    app.runtime.disconnect(&app.app_id).await.unwrap();
}
