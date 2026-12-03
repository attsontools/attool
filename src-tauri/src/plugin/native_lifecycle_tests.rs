mod host_lifecycle {
    use super::*;
    use tokio::time::timeout;

    #[tokio::test]
    async fn failed_startup_ownership_check_blocks_old_service_reuse() {
        let directory = tempdir().unwrap();
        let store_root = directory.path().join("plugins");
        let store = native_service_store(&store_root, b"signed-service", b"signed-service");
        let data = directory.path().join("http");
        std::fs::create_dir_all(&data).unwrap();
        let endpoint = data.join("service.endpoint.json");
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        write_test_endpoint(&endpoint, listener.local_addr().unwrap().port());
        std::fs::write(data.join("service.lock"), "secret-token\n4242").unwrap();
        let external = directory.path().join("standalone-service");
        std::fs::write(&external, b"external").unwrap();
        let (_stop, stopped) = oneshot::channel();
        let server = tokio::spawn(fake_persistent_service(
            listener,
            data.to_string_lossy().into_owned(),
            "com.attson.http",
            1,
            stopped,
        ));
        let processes = Arc::new(ExternalTestProcessControl {
            executable: external,
            running: AtomicBool::new(true),
            stops: AtomicUsize::new(0),
        });
        let runtime = NativeServiceRuntime::with_process_control(
            store,
            directory.path().to_path_buf(),
            Arc::new(NoopEventSink),
            processes.clone(),
        );

        let results = runtime.start_background_services().await;

        assert_eq!(
            results[0].1.as_ref().unwrap_err().code,
            "NATIVE_SERVICE_OWNER_UNVERIFIED"
        );
        server.await.unwrap();
        assert_eq!(
            runtime.connect("com.attson.http").await.unwrap_err().code,
            "NATIVE_SERVICE_OWNER_UNVERIFIED"
        );
        assert_eq!(processes.stops.load(Ordering::SeqCst), 0);
        assert!(!runtime.is_connected("com.attson.http"));
        assert!(endpoint.exists());
    }

    #[cfg(unix)]
    fn real_service_store(root: &Path) -> PluginStore {
        use std::os::unix::fs::PermissionsExt;
        let source = root.join("service-fixture.rs");
        let binary = root.join("service-fixture");
        std::fs::write(&source, r##"
use std::{env, fs, io::{BufRead, BufReader, Write}, net::TcpListener, thread, time::{Duration, Instant}};
fn id(line: &str) -> &str { line.split("\"requestId\":\"").nth(1).unwrap().split('"').next().unwrap() }
fn main() {
    let args: Vec<_> = env::args().collect();
    let endpoint = &args[args.iter().position(|a| a == "--endpoint").unwrap() + 1];
    let data = &args[args.iter().position(|a| a == "--data-directory").unwrap() + 1];
    fs::create_dir_all(data).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    fs::write(format!("{data}/service.lock"), format!("fixture-token\n{}", std::process::id())).unwrap();
    fs::write(format!("{endpoint}.tmp"), format!(r#"{{"port":{},"token":"fixture-token","serviceVersion":"0.1.0-alpha.0"}}"#, listener.local_addr().unwrap().port())).unwrap();
    fs::rename(format!("{endpoint}.tmp"), endpoint).unwrap();
    let until = Instant::now() + Duration::from_secs(30);
    while Instant::now() < until {
        if let Ok((mut stream, _)) = listener.accept() {
            stream.set_nonblocking(false).unwrap();
            thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 { return; }
                writeln!(stream, r#"{{"kind":"handshake","requestId":"{}"}}"#, id(&line)).unwrap();
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 { break; }
                    if writeln!(stream, r#"{{"kind":"response","requestId":"{}","result":{{"pid":{}}}}}"#, id(&line), std::process::id()).is_err() { break; }
                }
            });
        }
        thread::sleep(Duration::from_millis(5));
    }
}
"##).unwrap();
        let built = std::process::Command::new("rustc")
            .args(["--edition", "2021", "-o"])
            .arg(&binary)
            .arg(&source)
            .output()
            .unwrap();
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        let bytes = std::fs::read(binary).unwrap();
        let store_root = root.join("plugins");
        let store = native_service_store(&store_root, &bytes, &bytes);
        std::fs::set_permissions(
            store_root.join("apps/com.attson.http/0.1.0-alpha.0/native/service"),
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        store
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn real_host_restart_uses_a_new_service_pid() {
        use super::super::SystemExternalServiceProcessControl;
        let directory = tempdir().unwrap();
        let store = real_service_store(directory.path());
        let first = NativeServiceRuntime::with_event_sink(
            store.clone(),
            directory.path().to_path_buf(),
            Arc::new(NoopEventSink),
        );
        assert!(first
            .prepare_host_session()
            .await
            .iter()
            .all(|(_, result)| result.is_ok()));
        first.connect("com.attson.http").await.unwrap();
        let old_pid = first
            .request("com.attson.http", "data.tabs.list", json!({}))
            .await
            .unwrap()["pid"]
            .as_u64()
            .unwrap() as u32;

        assert!(first
            .shutdown()
            .await
            .iter()
            .all(|(_, result)| result.is_ok()));
        assert!(!SystemExternalServiceProcessControl
            .is_running(old_pid)
            .unwrap());

        let second = NativeServiceRuntime::with_event_sink(
            store,
            directory.path().to_path_buf(),
            Arc::new(NoopEventSink),
        );
        assert!(second
            .prepare_host_session()
            .await
            .iter()
            .all(|(_, result)| result.is_ok()));
        second.connect("com.attson.http").await.unwrap();
        let new_pid = second
            .request("com.attson.http", "data.tabs.list", json!({}))
            .await
            .unwrap()["pid"]
            .as_u64()
            .unwrap() as u32;
        assert_ne!(new_pid, old_pid);
        assert!(second
            .shutdown()
            .await
            .iter()
            .all(|(_, result)| result.is_ok()));
        assert!(!SystemExternalServiceProcessControl
            .is_running(new_pid)
            .unwrap());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn startup_replaces_an_orphaned_service_instead_of_reusing_its_pid() {
        use super::super::SystemExternalServiceProcessControl;
        let directory = tempdir().unwrap();
        let store = real_service_store(directory.path());
        let data = directory.path().join("http");
        let endpoint = data.join("service.endpoint.json");
        let executable = directory
            .path()
            .join("plugins/apps/com.attson.http/0.1.0-alpha.0/native/service");
        let mut orphan = std::process::Command::new(&executable)
            .arg("--endpoint")
            .arg(&endpoint)
            .arg("--data-directory")
            .arg(&data)
            .spawn()
            .unwrap();
        let old_pid = orphan.id();
        let reaped = std::thread::spawn(move || orphan.wait().unwrap());
        timeout(Duration::from_secs(5), async {
            while !endpoint.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let runtime = NativeServiceRuntime::with_event_sink(
            store,
            directory.path().to_path_buf(),
            Arc::new(NoopEventSink),
        );

        let prepared = runtime.prepare_host_session().await;
        assert!(
            prepared.iter().all(|(_, result)| result.is_ok()),
            "{prepared:?}"
        );
        assert!(!SystemExternalServiceProcessControl
            .is_running(old_pid)
            .unwrap());
        reaped.join().unwrap();
        runtime.connect("com.attson.http").await.unwrap();
        let new_pid = runtime
            .request("com.attson.http", "data.tabs.list", json!({}))
            .await
            .unwrap()["pid"]
            .as_u64()
            .unwrap() as u32;
        assert_ne!(new_pid, old_pid);
        assert!(runtime
            .shutdown()
            .await
            .iter()
            .all(|(_, result)| result.is_ok()));
        assert!(!SystemExternalServiceProcessControl
            .is_running(new_pid)
            .unwrap());
    }

    #[tokio::test]
    async fn host_shutdown_stops_all_eight_native_apps_and_rejects_new_work() {
        let directory = tempdir().unwrap();
        let store_root = directory.path().join("plugins");
        let stops = Arc::new(AtomicUsize::new(0));
        let runtime = NativeServiceRuntime::with_event_sink(
            PluginStore::open(store_root.clone()).unwrap(),
            directory.path().to_path_buf(),
            Arc::new(NoopEventSink),
        );
        for (index, app_id) in [
            "com.attson.http",
            "com.attson.aria2",
            "com.attson.clipboard",
            "com.attson.template",
            "com.attson.video",
            "com.attson.image",
            "com.attson.network",
            "com.attson.ai",
        ]
        .into_iter()
        .enumerate()
        {
            native_service_store_for(
                &store_root,
                app_id,
                &["host.theme.read"],
                b"signed-service",
                b"signed-service",
            );
            let data = data_directory_for(directory.path(), app_id).unwrap();
            std::fs::create_dir_all(&data).unwrap();
            let endpoint = data.join("service.endpoint.json");
            let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
            write_test_endpoint(&endpoint, listener.local_addr().unwrap().port());
            let (_stop, stopped) = oneshot::channel();
            let server = Arc::new(Mutex::new(Some(tokio::spawn(fake_persistent_service(
                listener,
                data.to_string_lossy().into_owned(),
                app_id,
                1,
                stopped,
            )))));
            let client = ServiceClient::connect(&endpoint, &data, app_id, "attool-test")
                .await
                .unwrap();
            runtime.clients.lock().unwrap().insert(
                app_id.to_string(),
                ConnectedService {
                    version: "0.1.0-alpha.0".to_string(),
                    generation: index as u64 + 1,
                    client,
                    process: Some(Box::new(OwnedTestProcess {
                        server,
                        stops: stops.clone(),
                    })),
                },
            );
        }

        let results = runtime.shutdown().await;

        assert_eq!(results.len(), 8);
        assert!(
            results.iter().all(|(_, result)| result.is_ok()),
            "{results:?}"
        );
        assert_eq!(stops.load(Ordering::SeqCst), 8);
        assert!(runtime.clients.lock().unwrap().is_empty());
        assert_eq!(
            runtime.connect("com.attson.http").await.unwrap_err().code,
            "NATIVE_SERVICE_HOST_CLOSING"
        );
        assert_eq!(
            runtime
                .request("com.attson.http", "data.tabs.list", json!({}))
                .await
                .unwrap_err()
                .code,
            "NATIVE_SERVICE_HOST_CLOSING"
        );
        assert!(!runtime.recovery_allowed("com.attson.ai"));
        assert!(runtime
            .shutdown()
            .await
            .iter()
            .all(|(_, result)| result.is_ok()));
        assert_eq!(
            stops.load(Ordering::SeqCst),
            8,
            "shutdown must not stop a process twice"
        );
    }

    #[tokio::test]
    async fn host_shutdown_prevents_a_waiting_connect_from_starting_a_service() {
        let directory = tempdir().unwrap();
        let store = native_service_store(
            &directory.path().join("plugins"),
            b"signed-service",
            b"signed-service",
        );
        let runtime = NativeServiceRuntime::with_event_sink(
            store,
            directory.path().to_path_buf(),
            Arc::new(NoopEventSink),
        );
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        runtime
            .connect_locks
            .lock()
            .unwrap()
            .insert("com.attson.http".to_string(), lock.clone());
        let guard = lock.lock().await;
        let connect = runtime.connect("com.attson.http");
        tokio::pin!(connect);
        assert!(timeout(Duration::from_millis(20), &mut connect)
            .await
            .is_err());

        runtime.begin_shutdown();
        drop(guard);

        assert_eq!(
            connect.await.unwrap_err().code,
            "NATIVE_SERVICE_HOST_CLOSING"
        );
        assert!(runtime.clients.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn host_startup_cleans_a_dead_service_without_signalling_a_process() {
        let directory = tempdir().unwrap();
        let store_root = directory.path().join("plugins");
        let store = native_service_store(&store_root, b"signed-service", b"signed-service");
        let data = directory.path().join("http");
        std::fs::create_dir_all(&data).unwrap();
        let endpoint = data.join("service.endpoint.json");
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        write_test_endpoint(&endpoint, listener.local_addr().unwrap().port());
        drop(listener);
        std::fs::write(data.join("service.lock"), "secret-token\n4242").unwrap();
        let processes = Arc::new(ExternalTestProcessControl {
            executable: store_root.join("apps/com.attson.http/0.1.0-alpha.0/native/service"),
            running: AtomicBool::new(false),
            stops: AtomicUsize::new(0),
        });
        let runtime = NativeServiceRuntime::with_process_control(
            store,
            directory.path().to_path_buf(),
            Arc::new(NoopEventSink),
            processes.clone(),
        );

        assert!(runtime.start_background_services().await.is_empty());

        assert_eq!(processes.stops.load(Ordering::SeqCst), 0);
        assert!(!endpoint.exists());
        assert!(!data.join("service.lock").exists());
    }

    #[tokio::test]
    async fn host_shutdown_keeps_a_failed_process_handle_and_blocks_recovery() {
        let directory = tempdir().unwrap();
        let store_root = directory.path().join("plugins");
        let store = native_service_store(&store_root, b"signed-service", b"signed-service");
        set_background_lifecycle(&store_root, "com.attson.http");
        let data = directory.path().join("http");
        std::fs::create_dir_all(&data).unwrap();
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let endpoint = data.join("service.endpoint.json");
        write_test_endpoint(&endpoint, listener.local_addr().unwrap().port());
        let (_stop, stopped) = oneshot::channel();
        let server = tokio::spawn(fake_persistent_service(
            listener,
            data.to_string_lossy().into_owned(),
            "com.attson.http",
            1,
            stopped,
        ));
        let client = ServiceClient::connect(&endpoint, &data, "com.attson.http", "attool-test")
            .await
            .unwrap();
        let attempts = Arc::new(AtomicUsize::new(0));
        let runtime = NativeServiceRuntime::with_event_sink(
            store,
            directory.path().to_path_buf(),
            Arc::new(NoopEventSink),
        );
        runtime.clients.lock().unwrap().insert(
            "com.attson.http".to_string(),
            ConnectedService {
                version: "0.1.0-alpha.0".to_string(),
                generation: 1,
                client,
                process: Some(Box::new(FailingTerminateProcess {
                    attempts: attempts.clone(),
                })),
            },
        );

        let results = runtime.shutdown().await;

        assert_eq!(
            results[0].1.as_ref().unwrap_err().code,
            "NATIVE_SERVICE_STOP_FAILED"
        );
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        assert!(runtime
            .clients
            .lock()
            .unwrap()
            .contains_key("com.attson.http"));
        assert!(!runtime.recovery_allowed("com.attson.http"));
        assert_eq!(
            runtime.connect("com.attson.http").await.unwrap_err().code,
            "NATIVE_SERVICE_HOST_CLOSING"
        );
        server.abort();
    }

    #[tokio::test]
    async fn host_startup_stops_a_previous_on_demand_service() {
        let directory = tempdir().unwrap();
        let store_root = directory.path().join("plugins");
        let store = native_service_store(&store_root, b"signed-service", b"signed-service");
        let data = directory.path().join("http");
        std::fs::create_dir_all(&data).unwrap();
        let endpoint = data.join("service.endpoint.json");
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        write_test_endpoint(&endpoint, listener.local_addr().unwrap().port());
        std::fs::write(data.join("service.lock"), "secret-token\n4242").unwrap();
        let (_stop, stopped) = oneshot::channel();
        let server = tokio::spawn(fake_persistent_service(
            listener,
            data.to_string_lossy().into_owned(),
            "com.attson.http",
            1,
            stopped,
        ));
        let processes = Arc::new(ExternalTestProcessControl {
            executable: store_root.join("apps/com.attson.http/0.1.0-alpha.0/native/service"),
            running: AtomicBool::new(true),
            stops: AtomicUsize::new(0),
        });
        let runtime = NativeServiceRuntime::with_process_control(
            store,
            directory.path().to_path_buf(),
            Arc::new(NoopEventSink),
            processes.clone(),
        );

        let results = runtime.start_background_services().await;

        assert!(results.is_empty(), "on-demand services must stay lazy");
        assert_eq!(
            processes.stops.load(Ordering::SeqCst),
            1,
            "a new host must stop the previous host's service even when its version matches"
        );
        assert!(!endpoint.exists());
        assert!(!data.join("service.lock").exists());
        server.abort();
    }
}
