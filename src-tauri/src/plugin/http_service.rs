use super::development::manifest_id;
use std::{
    collections::{HashMap, HashSet},
    io,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Duration as StdDuration,
};

use chrono::Utc;
use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{tcp::OwnedWriteHalf, TcpStream},
    sync::{broadcast, oneshot, watch, Mutex as AsyncMutex},
    time::{sleep, timeout, Duration, Instant},
};
use uuid::Uuid;

use super::install::{InstalledPlugin, PluginStore};

#[path = "native_lifecycle.rs"]
mod lifecycle;

const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

#[cfg(all(test, unix))]
#[path = "image_production_tests.rs"]
mod image_production_tests;

#[cfg(all(test, unix))]
#[path = "extracted_production_tests.rs"]
mod extracted_production_tests;

const READINESS_POLL_INTERVAL: Duration = Duration::from_millis(25);
const REPLACEMENT_STOP_TIMEOUT: Duration = Duration::from_secs(5);
const RECOVERY_DELAYS: [Duration; 6] = [
    Duration::from_millis(250),
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(10),
    Duration::from_secs(15),
];

trait NativeServiceEventSink: Send + Sync {
    fn emit(&self, app_id: &str, service_version: &str, generation: u64, event: Value);

    fn emit_status(&self, _status: &NativeServiceStatus) {}
    fn invalidate(&self, _app_id: &str) {}
}

struct TauriEventSink(AppHandle);

impl NativeServiceEventSink for TauriEventSink {
    fn emit(&self, app_id: &str, service_version: &str, generation: u64, event: Value) {
        let Some(native_services) = self.0.try_state::<NativeServiceRuntime>() else {
            eprintln!("cannot route native service event for {app_id}: runtime is unavailable");
            return;
        };
        if !native_services.accepts_live_connection(app_id, service_version, generation) {
            return;
        }
        if manifest_id(app_id) == "com.attson.image" && event["type"] == "image.resource.release" {
            if let (Some(runtime), Some(resource_id)) = (
                self.0.try_state::<super::commands::PluginRuntime>(),
                event["resourceId"].as_str(),
            ) {
                runtime.release_app_resource(app_id, resource_id);
            }
        }
        if let Some(runtime) = self
            .0
            .try_state::<super::auxiliary_window::AuxiliaryWindowRuntime>()
        {
            runtime.route_native_event(&self.0, app_id, service_version, generation, event);
            return;
        }
        if let Err(error) = self.0.emit_to(
            "main",
            "plugin://native-service-event",
            json!({ "appId": app_id, "event": event }),
        ) {
            eprintln!("cannot emit native service event for {app_id}: {error}");
        }
    }

    fn invalidate(&self, app_id: &str) {
        if let Some(auxiliary) = self
            .0
            .try_state::<super::auxiliary_window::AuxiliaryWindowRuntime>()
        {
            auxiliary.invalidate_native(app_id);
        }
        if let Some(runtime) = self.0.try_state::<super::commands::PluginRuntime>() {
            runtime.revoke_app_resources(app_id);
        }
        if let Some(shortcuts) = self.0.try_state::<super::shortcuts::ShortcutRuntime>() {
            shortcuts.clear_app(&self.0, app_id);
        }
    }

    fn emit_status(&self, status: &NativeServiceStatus) {
        if let Err(error) = self
            .0
            .emit_to("main", "plugin://native-service-status", status)
        {
            eprintln!(
                "cannot emit native service status for {}: {error}",
                status.app_id
            );
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeServiceStatus {
    pub app_id: String,
    pub state: String,
    pub error_code: Option<String>,
    pub message: Option<String>,
    pub correlation_id: Option<String>,
    pub updated_at: i64,
}

#[derive(Clone)]
pub struct NativeServiceRuntime {
    store: Arc<Mutex<PluginStore>>,
    app_data_root: PathBuf,
    event_sink: Arc<dyn NativeServiceEventSink>,
    clients: Arc<Mutex<HashMap<String, ConnectedService>>>,
    connect_locks: Arc<Mutex<HashMap<String, Arc<AsyncMutex<()>>>>>,
    statuses: Arc<Mutex<HashMap<String, NativeServiceStatus>>>,
    recovery: Arc<Mutex<RecoveryState>>,
    next_connection_generation: Arc<AtomicU64>,
    invalidated_generations: Arc<Mutex<HashMap<String, u64>>>,
    external_processes: Arc<dyn ExternalServiceProcessControl>,
    image_selections: Arc<Mutex<super::image_selection::ImageSelections>>,
    lifecycle: Arc<lifecycle::HostLifecycle>,
}

struct ConnectedService {
    version: String,
    generation: u64,
    client: ServiceClient,
    process: Option<Box<dyn ServiceProcess>>,
}

#[derive(Default)]
struct RecoveryState {
    suppressed: HashSet<String>,
    running: HashSet<String>,
}

impl NativeServiceRuntime {
    pub fn new(store: PluginStore, app_data_root: PathBuf, app: AppHandle) -> Self {
        Self::with_sink(store, app_data_root, Arc::new(TauriEventSink(app)))
    }

    #[cfg(test)]
    fn with_event_sink(
        store: PluginStore,
        app_data_root: PathBuf,
        event_sink: Arc<dyn NativeServiceEventSink>,
    ) -> Self {
        Self::with_sink(store, app_data_root, event_sink)
    }

    fn with_sink(
        store: PluginStore,
        app_data_root: PathBuf,
        event_sink: Arc<dyn NativeServiceEventSink>,
    ) -> Self {
        Self::with_process_control(
            store,
            app_data_root,
            event_sink,
            Arc::new(SystemExternalServiceProcessControl),
        )
    }

    fn with_process_control(
        store: PluginStore,
        app_data_root: PathBuf,
        event_sink: Arc<dyn NativeServiceEventSink>,
        external_processes: Arc<dyn ExternalServiceProcessControl>,
    ) -> Self {
        Self {
            store: Arc::new(Mutex::new(store)),
            app_data_root,
            event_sink,
            clients: Arc::new(Mutex::new(HashMap::new())),
            connect_locks: Arc::new(Mutex::new(HashMap::new())),
            statuses: Arc::new(Mutex::new(HashMap::new())),
            recovery: Arc::new(Mutex::new(RecoveryState::default())),
            next_connection_generation: Arc::new(AtomicU64::new(0)),
            invalidated_generations: Arc::new(Mutex::new(HashMap::new())),
            external_processes,
            image_selections: Arc::new(Mutex::new(
                super::image_selection::ImageSelections::default(),
            )),
            lifecycle: Arc::new(lifecycle::HostLifecycle::default()),
        }
    }

    pub async fn connect(&self, app_id: &str) -> Result<(), NativeServiceError> {
        self.ensure_host_open()?;
        self.set_recovery_suppressed(app_id, false);
        self.connect_observed(app_id, true).await
    }

    async fn connect_observed(
        &self,
        app_id: &str,
        schedule_recovery: bool,
    ) -> Result<(), NativeServiceError> {
        let correlation_id = Uuid::new_v4().to_string();
        self.record_status(NativeServiceStatus {
            app_id: app_id.to_string(),
            state: "connecting".to_string(),
            error_code: None,
            message: None,
            correlation_id: Some(correlation_id.clone()),
            updated_at: Utc::now().timestamp_millis(),
        });
        let result = self.connect_inner(app_id).await;
        let status = match &result {
            Ok(()) => NativeServiceStatus {
                app_id: app_id.to_string(),
                state: "connected".to_string(),
                error_code: None,
                message: None,
                correlation_id: Some(correlation_id),
                updated_at: Utc::now().timestamp_millis(),
            },
            Err(error) => NativeServiceStatus {
                app_id: app_id.to_string(),
                state: "unavailable".to_string(),
                error_code: Some(error.code.clone()),
                message: Some(error.message.clone()),
                correlation_id: Some(correlation_id),
                updated_at: Utc::now().timestamp_millis(),
            },
        };
        self.record_status(status);
        if schedule_recovery {
            if let Err(error) = &result {
                self.schedule_recovery(app_id, error.clone());
            }
        }
        result
    }

    async fn connect_inner(&self, app_id: &str) -> Result<(), NativeServiceError> {
        let connect_lock = {
            let mut locks = self.connect_locks.lock().map_err(|_| {
                NativeServiceError::new(
                    "NATIVE_SERVICE_STATE_LOCK_FAILED",
                    "Native service state lock failed",
                )
            })?;
            Arc::clone(
                locks
                    .entry(app_id.to_string())
                    .or_insert_with(|| Arc::new(AsyncMutex::new(()))),
            )
        };
        let _connect_guard = connect_lock.lock().await;
        self.ensure_host_open()?;
        let plugin = self.installed_plugin(app_id)?;
        self.retry_startup_cleanup(&plugin).await?;
        let service = plugin.native_service.as_ref().ok_or_else(|| {
            NativeServiceError::new(
                "NATIVE_SERVICE_NOT_DECLARED",
                "Plugin does not declare a native service",
            )
        })?;
        if service.protocol_version != 1 {
            return Err(NativeServiceError::new(
                "NATIVE_SERVICE_PROTOCOL_UNSUPPORTED",
                format!(
                    "Native service protocol {} is not supported",
                    service.protocol_version
                ),
            ));
        }
        let executable = plugin.root.join(&service.entry);
        let bytes = std::fs::read(&executable).map_err(|error| {
            NativeServiceError::new(
                "NATIVE_SERVICE_BINARY_READ_FAILED",
                format!("Cannot read installed native service: {error}"),
            )
        })?;
        if hex::encode(Sha256::digest(&bytes)) != service.sha256 {
            return Err(NativeServiceError::new(
                "NATIVE_SERVICE_BINARY_HASH_MISMATCH",
                "Installed native service does not match the signed manifest",
            ));
        }
        if self
            .clients
            .lock()
            .map_err(|_| {
                NativeServiceError::new(
                    "NATIVE_SERVICE_STATE_LOCK_FAILED",
                    "Native service state lock failed",
                )
            })?
            .get(app_id)
            .is_some_and(|connected| {
                connected.version == plugin.version
                    && !connected.client.is_disconnected()
                    && self.generation_is_current(app_id, connected.generation)
            })
        {
            return Ok(());
        }

        let stale = {
            let mut clients = self.clients.lock().map_err(|_| {
                NativeServiceError::new(
                    "NATIVE_SERVICE_STATE_LOCK_FAILED",
                    "Native service state lock failed",
                )
            })?;
            clients.remove(app_id)
        };
        if let Some(mut stale) = stale {
            self.invalidate_generation(app_id, stale.generation);
            if let Some(process) = stale.process.as_mut() {
                if let Err(error) = process.terminate() {
                    self.clients
                        .lock()
                        .map_err(|_| {
                            NativeServiceError::new(
                                "NATIVE_SERVICE_STATE_LOCK_FAILED",
                                "Native service state lock failed",
                            )
                        })?
                        .insert(app_id.to_string(), stale);
                    return Err(stop_failed("Cannot stop previous native service", error));
                }
            }
        }

        let data_directory = data_directory_for(&self.app_data_root, app_id)?;
        let mut supervisor = ServiceSupervisor::new(
            data_directory.join("service.endpoint.json"),
            data_directory,
            executable,
            app_id,
            format!("attool-{app_id}-{}", Uuid::new_v4()),
            service.version.clone(),
            StdDuration::from_secs(10),
        );
        let (client, process) = supervisor.connect_managed().await?;
        let mut events = client.subscribe();
        let mut disconnects = client.subscribe_disconnect();
        let event_sink = Arc::clone(&self.event_sink);
        let event_app_id = app_id.to_string();
        let event_service_version = plugin.version.clone();
        let generation = self
            .next_connection_generation
            .fetch_add(1, Ordering::Relaxed)
            + 1;
        self.clients
            .lock()
            .map_err(|_| {
                NativeServiceError::new(
                    "NATIVE_SERVICE_STATE_LOCK_FAILED",
                    "Native service state lock failed",
                )
            })?
            .insert(
                app_id.to_string(),
                ConnectedService {
                    version: plugin.version,
                    generation,
                    client,
                    process,
                },
            );
        let runtime = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    event = events.recv() => match event {
                        Ok(event) => {
                            if runtime.accepts_connection(
                                &event_app_id,
                                &event_service_version,
                                generation,
                            ) {
                                event_sink.emit(&event_app_id, &event_service_version, generation, event);
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => break,
                    },
                    changed = disconnects.changed() => {
                        let error = if changed.is_ok() {
                            disconnects.borrow().clone().unwrap_or_else(disconnected)
                        } else {
                            disconnected()
                        };
                        runtime.handle_connection_closed(&event_app_id, generation, error).await;
                        break;
                    }
                }
            }
        });
        Ok(())
    }

    pub async fn start_background_services(&self) -> Vec<(String, Result<(), NativeServiceError>)> {
        let startup = self.prepare_host_session().await;
        let app_ids = match self.background_app_ids() {
            Ok(app_ids) => app_ids,
            Err(error) => return vec![(String::new(), Err(error))],
        };
        let mut results: Vec<_> = startup
            .into_iter()
            .filter(|(app_id, result)| result.is_err() && !app_ids.contains(app_id))
            .collect();
        results.extend(
            join_all(app_ids.into_iter().map(|app_id| async move {
                let result = self.connect(&app_id).await;
                (app_id, result)
            }))
            .await,
        );
        results
    }

    pub async fn disconnect(&self, app_id: &str) -> Result<(), NativeServiceError> {
        self.disconnect_inner(app_id, false).await
    }

    pub async fn disconnect_for_replacement(&self, app_id: &str) -> Result<(), NativeServiceError> {
        self.disconnect_inner(app_id, true).await
    }

    async fn disconnect_inner(
        &self,
        app_id: &str,
        replacing_version: bool,
    ) -> Result<(), NativeServiceError> {
        self.set_recovery_suppressed(app_id, true);
        let generation = self
            .clients
            .lock()
            .ok()
            .and_then(|clients| clients.get(app_id).map(|c| c.generation))
            .unwrap_or_else(|| self.next_connection_generation.load(Ordering::Acquire));
        self.invalidate_generation(app_id, generation);
        let connect_lock = {
            let mut locks = self.connect_locks.lock().map_err(|_| {
                NativeServiceError::new(
                    "NATIVE_SERVICE_STATE_LOCK_FAILED",
                    "Native service state lock failed",
                )
            })?;
            Arc::clone(
                locks
                    .entry(app_id.to_string())
                    .or_insert_with(|| Arc::new(AsyncMutex::new(()))),
            )
        };
        let _connect_guard = connect_lock.lock().await;
        let plugin = replacing_version
            .then(|| self.installed_plugin(app_id))
            .transpose()?;
        let connected = self
            .clients
            .lock()
            .map_err(|_| {
                NativeServiceError::new(
                    "NATIVE_SERVICE_STATE_LOCK_FAILED",
                    "Native service state lock failed",
                )
            })?
            .remove(app_id);
        let Some(mut connected) = connected else {
            if let Some(plugin) = plugin.as_ref() {
                self.stop_previous_host_service(plugin, false).await?;
            }
            self.record_disconnected(app_id);
            return Ok(());
        };
        self.invalidate_generation(app_id, connected.generation);
        let stop_result = if let Some(process) = connected.process.as_mut() {
            process
                .terminate()
                .map_err(|error| stop_failed("Cannot stop native service", error))
        } else if let Some(plugin) = plugin.as_ref() {
            self.stop_previous_host_service(plugin, true).await
        } else {
            Ok(())
        };
        if let Err(error) = stop_result {
            self.clients
                .lock()
                .map_err(|_| {
                    NativeServiceError::new(
                        "NATIVE_SERVICE_STATE_LOCK_FAILED",
                        "Native service state lock failed",
                    )
                })?
                .insert(app_id.to_string(), connected);
            return Err(error);
        }
        self.record_disconnected(app_id);
        Ok(())
    }

    async fn stop_previous_host_service(
        &self,
        plugin: &InstalledPlugin,
        connection_verified: bool,
    ) -> Result<(), NativeServiceError> {
        let Some(service) = plugin.native_service.as_ref() else {
            return Ok(());
        };
        let expected_executable = plugin.root.join(&service.entry);
        let bytes = std::fs::read(&expected_executable).map_err(|error| {
            NativeServiceError::new(
                "NATIVE_SERVICE_BINARY_READ_FAILED",
                format!("Cannot read installed native service: {error}"),
            )
        })?;
        if hex::encode(Sha256::digest(&bytes)) != service.sha256 {
            return Err(NativeServiceError::new(
                "NATIVE_SERVICE_BINARY_HASH_MISMATCH",
                "Installed native service does not match the signed manifest",
            ));
        }

        let data_directory = data_directory_for(&self.app_data_root, &plugin.app_id)?;
        let endpoint_path = data_directory.join("service.endpoint.json");
        if !endpoint_path.exists() {
            return if connection_verified {
                Err(owner_unverified(
                    "Native service endpoint disappeared before ownership was verified",
                ))
            } else {
                Ok(())
            };
        }
        let endpoint = read_endpoint(&endpoint_path)?;
        let lock_path = data_directory.join("service.lock");
        let lease = read_service_lease(&lock_path)?;
        if lease.token != endpoint.token {
            return Err(owner_unverified(
                "Native service endpoint and process lease do not match",
            ));
        }
        if lease.pid == std::process::id() {
            return Err(owner_unverified(
                "Native service lease points to the AT Tool host process",
            ));
        }
        if !connection_verified
            && !self
                .external_processes
                .is_running(lease.pid)
                .map_err(|error| {
                    owner_unverified(format!("Cannot inspect Native service process: {error}"))
                })?
        {
            cleanup_stopped_service_files(&endpoint_path, &lock_path, &endpoint.token)?;
            return Ok(());
        }
        if endpoint.service_version != plugin.version {
            return Err(owner_unverified(format!(
                "Running Native service version {} is not the installed plugin version {}",
                endpoint.service_version, plugin.version
            )));
        }
        if !connection_verified {
            let verification = ServiceClient::connect(
                &endpoint_path,
                &data_directory,
                &plugin.app_id,
                &format!("attool-replacement-check-{}", Uuid::new_v4()),
            )
            .await
            .map_err(|error| {
                owner_unverified(format!(
                    "Cannot verify the running Native service owner [{}]: {}",
                    error.code, error.message
                ))
            })?;
            drop(verification);
        }
        let actual_executable =
            self.external_processes
                .executable_path(lease.pid)
                .map_err(|error| {
                    owner_unverified(format!("Cannot identify Native service process: {error}"))
                })?;
        let expected_executable = std::fs::canonicalize(&expected_executable).map_err(|error| {
            owner_unverified(format!(
                "Cannot resolve installed Native service path: {error}"
            ))
        })?;
        let actual_executable = std::fs::canonicalize(&actual_executable).map_err(|error| {
            owner_unverified(format!(
                "Cannot resolve running Native service path: {error}"
            ))
        })?;
        if !same_executable_path(&actual_executable, &expected_executable) {
            return Err(owner_unverified(
                "Another application owns the Native service; close it before retrying the update",
            ));
        }

        let current_endpoint = read_endpoint(&endpoint_path)?;
        let current_lease = read_service_lease(&lock_path)?;
        let current_executable = self
            .external_processes
            .executable_path(current_lease.pid)
            .and_then(std::fs::canonicalize)
            .map_err(|error| {
                owner_unverified(format!("Cannot revalidate Native service process: {error}"))
            })?;
        if current_endpoint.token != endpoint.token
            || current_lease.token != endpoint.token
            || current_lease.pid != lease.pid
            || !same_executable_path(&current_executable, &expected_executable)
        {
            return Err(owner_unverified(
                "Native service ownership changed before the previous process could be stopped",
            ));
        }

        self.external_processes
            .terminate(lease.pid)
            .map_err(|error| stop_failed("Cannot stop previous Native service", error))?;
        wait_for_external_process_exit(
            self.external_processes.as_ref(),
            lease.pid,
            REPLACEMENT_STOP_TIMEOUT,
        )
        .await?;
        cleanup_stopped_service_files(&endpoint_path, &lock_path, &endpoint.token)?;
        Ok(())
    }

    pub fn statuses(&self) -> Result<Vec<NativeServiceStatus>, NativeServiceError> {
        self.statuses
            .lock()
            .map(|statuses| statuses.values().cloned().collect())
            .map_err(|_| {
                NativeServiceError::new(
                    "NATIVE_SERVICE_STATE_LOCK_FAILED",
                    "Native service status lock failed",
                )
            })
    }

    pub(crate) fn status_for(&self, app_id: &str) -> Option<NativeServiceStatus> {
        self.statuses
            .lock()
            .ok()
            .and_then(|statuses| statuses.get(app_id).cloned())
    }

    fn record_disconnected(&self, app_id: &str) {
        self.record_status(NativeServiceStatus {
            app_id: app_id.to_string(),
            state: "disconnected".to_string(),
            error_code: None,
            message: None,
            correlation_id: None,
            updated_at: Utc::now().timestamp_millis(),
        });
    }

    fn record_status(&self, mut status: NativeServiceStatus) {
        if let Ok(mut statuses) = self.statuses.lock() {
            if let Some(current) = statuses.get(&status.app_id) {
                status.updated_at = status.updated_at.max(current.updated_at.saturating_add(1));
            }
            statuses.insert(status.app_id.clone(), status.clone());
        }
        self.event_sink.emit_status(&status);
    }

    fn set_recovery_suppressed(&self, app_id: &str, suppressed: bool) {
        if let Ok(mut recovery) = self.recovery.lock() {
            if suppressed {
                recovery.suppressed.insert(app_id.to_string());
            } else {
                recovery.suppressed.remove(app_id);
            }
        }
    }

    fn recovery_allowed(&self, app_id: &str) -> bool {
        if self.ensure_host_open().is_err() {
            return false;
        }
        if self
            .recovery
            .lock()
            .map(|recovery| recovery.suppressed.contains(app_id))
            .unwrap_or(true)
        {
            return false;
        }
        self.background_service_enabled(app_id)
    }

    pub(super) fn background_service_enabled(&self, app_id: &str) -> bool {
        self.installed_plugin(app_id)
            .ok()
            .and_then(|plugin| plugin.native_service)
            .is_some_and(|service| service.lifecycle == "background")
    }

    fn schedule_recovery(&self, app_id: &str, error: NativeServiceError) {
        if !self.recovery_allowed(app_id) {
            return;
        }
        let started = self
            .recovery
            .lock()
            .map(|mut recovery| {
                !recovery.suppressed.contains(app_id) && recovery.running.insert(app_id.to_string())
            })
            .unwrap_or(false);
        if !started {
            return;
        }
        self.record_recovering(app_id, &error);
        let runtime = self.clone();
        let app_id = app_id.to_string();
        tokio::spawn(async move {
            runtime.run_recovery(&app_id, error).await;
            if let Ok(mut recovery) = runtime.recovery.lock() {
                recovery.running.remove(&app_id);
            }
            if runtime.recovery_allowed(&app_id) && !runtime.is_connected(&app_id) {
                runtime.schedule_recovery(&app_id, disconnected());
            }
        });
    }

    async fn run_recovery(&self, app_id: &str, mut last_error: NativeServiceError) {
        let mut attempt = 0usize;
        loop {
            if !self.recovery_allowed(app_id) || self.is_connected(app_id) {
                return;
            }
            self.record_recovering(app_id, &last_error);
            sleep(RECOVERY_DELAYS[attempt.min(RECOVERY_DELAYS.len() - 1)]).await;
            if !self.recovery_allowed(app_id) || self.is_connected(app_id) {
                return;
            }
            match self.connect_observed(app_id, false).await {
                Ok(()) => return,
                Err(error) => last_error = error,
            }
            attempt = attempt.saturating_add(1);
        }
    }

    fn record_recovering(&self, app_id: &str, error: &NativeServiceError) {
        self.record_status(NativeServiceStatus {
            app_id: app_id.to_string(),
            state: "recovering".to_string(),
            error_code: Some(error.code.clone()),
            message: Some(error.message.clone()),
            correlation_id: Some(Uuid::new_v4().to_string()),
            updated_at: Utc::now().timestamp_millis(),
        });
    }

    async fn handle_connection_closed(
        &self,
        app_id: &str,
        generation: u64,
        error: NativeServiceError,
    ) {
        let connect_lock = {
            let Ok(mut locks) = self.connect_locks.lock() else {
                return;
            };
            Arc::clone(
                locks
                    .entry(app_id.to_string())
                    .or_insert_with(|| Arc::new(AsyncMutex::new(()))),
            )
        };
        let _connect_guard = connect_lock.lock().await;
        let disconnected = self.clients.lock().ok().and_then(|mut clients| {
            clients
                .get(app_id)
                .is_some_and(|connected| connected.generation == generation)
                .then(|| clients.remove(app_id))
                .flatten()
        });
        let Some(mut disconnected) = disconnected else {
            return;
        };
        self.invalidate_generation(app_id, generation);
        let error = if let Some(process) = disconnected.process.as_mut() {
            match process.terminate() {
                Ok(()) => error,
                Err(terminate_error) => {
                    let error =
                        stop_failed("Cannot stop disconnected native service", terminate_error);
                    if let Ok(mut clients) = self.clients.lock() {
                        clients.insert(app_id.to_string(), disconnected);
                    }
                    error
                }
            }
        } else {
            error
        };
        if self.recovery_allowed(app_id) {
            self.schedule_recovery(app_id, error);
        } else {
            self.record_status(NativeServiceStatus {
                app_id: app_id.to_string(),
                state: "unavailable".to_string(),
                error_code: Some(error.code.clone()),
                message: Some(error.message.clone()),
                correlation_id: Some(Uuid::new_v4().to_string()),
                updated_at: Utc::now().timestamp_millis(),
            });
        }
    }

    pub(super) fn is_connected(&self, app_id: &str) -> bool {
        self.clients
            .lock()
            .ok()
            .and_then(|clients| {
                clients
                    .get(app_id)
                    .map(|connected| !connected.client.is_disconnected())
            })
            .unwrap_or(false)
    }

    fn background_app_ids(&self) -> Result<Vec<String>, NativeServiceError> {
        let plugins = self
            .store
            .lock()
            .map_err(|_| {
                NativeServiceError::new(
                    "NATIVE_SERVICE_STORE_LOCK_FAILED",
                    "Plugin store lock failed",
                )
            })?
            .list_enabled()
            .map_err(|error| NativeServiceError::new(error.code, error.message))?;
        Ok(plugins
            .into_iter()
            .filter(|plugin| super::development::identity(&plugin.app_id).is_none())
            .filter(|plugin| {
                plugin
                    .native_service
                    .as_ref()
                    .is_some_and(|service| service.lifecycle == "background")
            })
            .map(|plugin| plugin.app_id)
            .collect())
    }

    pub(super) fn accepts_live_connection(
        &self,
        app_id: &str,
        service_version: &str,
        generation: u64,
    ) -> bool {
        self.clients
            .lock()
            .ok()
            .and_then(|clients| {
                clients.get(app_id).map(|connected| {
                    connected.version == service_version
                        && connected.generation == generation
                        && !connected.client.is_disconnected()
                        && self.generation_is_current(app_id, generation)
                })
            })
            .unwrap_or(false)
    }

    fn generation_is_current(&self, app_id: &str, generation: u64) -> bool {
        if self.ensure_host_open().is_err() {
            return false;
        }
        self.invalidated_generations
            .lock()
            .ok()
            .is_some_and(|invalidated| {
                invalidated
                    .get(app_id)
                    .is_none_or(|previous| generation > *previous)
            })
    }
    fn invalidate_generation(&self, app_id: &str, generation: u64) {
        if let Ok(mut invalidated) = self.invalidated_generations.lock() {
            let previous = invalidated.entry(app_id.into()).or_default();
            *previous = (*previous).max(generation);
        }
        if manifest_id(app_id) == "com.attson.image" {
            if let Ok(mut selections) = self.image_selections.lock() {
                selections.revoke_generation(generation);
            }
        }
        self.event_sink.invalidate(app_id);
    }
    pub(super) fn live_identity(&self, app_id: &str) -> Option<(String, u64)> {
        let identity = self
            .clients
            .lock()
            .ok()?
            .get(app_id)
            .map(|c| (c.version.clone(), c.generation))?;
        self.accepts_live_connection(app_id, &identity.0, identity.1)
            .then_some(identity)
    }
    pub(super) fn current_plugin(
        &self,
        app_id: &str,
        version: &str,
        generation: u64,
    ) -> Result<InstalledPlugin, NativeServiceError> {
        let plugin = self.installed_plugin(app_id)?;
        if plugin.version != version || !self.accepts_live_connection(app_id, version, generation) {
            return Err(NativeServiceError::new(
                "NATIVE_SERVICE_NOT_CONNECTED",
                "Native service connection is unavailable",
            ));
        }
        Ok(plugin)
    }
    pub(super) fn resource_connection_is_current(
        &self,
        app_id: &str,
        version: &str,
        generation: u64,
    ) -> bool {
        self.current_plugin(app_id, version, generation)
            .ok()
            .is_some_and(|plugin| {
                manifest_id(app_id) == "com.attson.image"
                    && plugin
                        .permissions
                        .iter()
                        .any(|p| matches!(p.as_str(), "host.image.process" | "host.image.capture"))
            })
    }
    pub(super) async fn resource_descriptor(
        &self,
        app_id: &str,
        resource_id: &str,
    ) -> Result<
        (
            InstalledPlugin,
            u64,
            super::frame_resource::VerifiedResource,
        ),
        NativeServiceError,
    > {
        let invalid = || {
            NativeServiceError::new(
                "HOST_RESOURCE_INVALID",
                "Frame resource is unavailable or invalid",
            )
        };
        if manifest_id(app_id) != "com.attson.image"
            || !super::frame_resource::valid_id(resource_id)
        {
            return Err(invalid());
        }
        let plugin = self.installed_plugin(app_id).map_err(|_| invalid())?;
        let (client, generation) = self
            .clients
            .lock()
            .map_err(|_| invalid())?
            .get(app_id)
            .filter(|connected| connected.version == plugin.version)
            .map(|connected| (connected.client.clone(), connected.generation))
            .ok_or_else(invalid)?;
        if !self.resource_connection_is_current(app_id, &plugin.version, generation) {
            return Err(invalid());
        }
        if !client.resource_is_live(resource_id) {
            return Err(invalid());
        }
        let result = client
            .private_request("resource", json!({"resourceId":resource_id}))
            .await
            .map_err(|_| invalid())?;
        let descriptor =
            serde_json::from_value::<super::frame_resource::PrivateResourceDescriptor>(result)
                .map_err(|_| invalid())?;
        let runtime = self.clone();
        let id = app_id.to_string();
        let version = plugin.version.clone();
        let bound_resource_id = resource_id.to_string();
        let resource_client = client.clone();
        let valid: super::frame_resource::ResourceValidity = Arc::new(move || {
            runtime.resource_connection_is_current(&id, &version, generation)
                && resource_client.resource_is_live(&bound_resource_id)
        });
        let root = data_directory_for(&self.app_data_root, app_id).map_err(|_| invalid())?;
        let resource = descriptor
            .verify(&root, resource_id, super::frame_resource::now_ms(), valid)
            .map_err(|_| invalid())?;
        Ok((plugin, generation, resource))
    }

    fn accepts_connection(&self, app_id: &str, service_version: &str, generation: u64) -> bool {
        self.clients
            .lock()
            .ok()
            .and_then(|clients| {
                clients.get(app_id).map(|connected| {
                    connected.version == service_version && connected.generation == generation
                })
            })
            .unwrap_or(false)
    }

    fn image_context(
        &self,
        app_id: &str,
        permission: Option<&str>,
    ) -> Result<(InstalledPlugin, u64, ServiceClient), NativeServiceError> {
        let invalid = image_unavailable;
        let (version, generation) = self.live_identity(app_id).ok_or_else(invalid)?;
        let plugin = self
            .current_plugin(app_id, &version, generation)
            .map_err(|_| invalid())?;
        if !plugin
            .native_service
            .as_ref()
            .is_some_and(|s| s.lifecycle == "background")
            || !plugin
                .permissions
                .iter()
                .any(|p| p == "host.image.process" || p == "host.image.capture")
            || permission
                .is_some_and(|permission| !plugin.permissions.iter().any(|p| p == permission))
            || permission == Some("host.image.capture")
                && (!plugin.permissions.iter().any(|p| p == "host.ui.auxiliary")
                    || !["capture-overlay", "recording-overlay"].iter().all(|id| {
                        plugin
                            .windows
                            .get(*id)
                            .is_some_and(|w| w.presentation == "fullscreenOverlay")
                    }))
        {
            return Err(NativeServiceError::new(
                "HOST_PERMISSION_DENIED",
                "Image service permission is not granted",
            ));
        }
        let client = self
            .clients
            .lock()
            .map_err(|_| invalid())?
            .get(app_id)
            .filter(|c| c.generation == generation && c.version == version)
            .map(|c| c.client.clone())
            .ok_or_else(invalid)?;
        Ok((plugin, generation, client))
    }
    pub(super) fn revoke_image_frame(&self, frame: &str) {
        if let Ok(mut selections) = self.image_selections.lock() {
            selections.revoke_frame(frame);
        }
    }
    async fn image_request(
        &self,
        app_id: &str,
        frame: &str,
        method: &str,
        mut params: Value,
        frame_valid: impl Fn() -> bool,
    ) -> Result<Value, NativeServiceError> {
        let permission = required_permission(method)?;
        if !matches!(permission, "host.image.process" | "host.image.capture") || !frame_valid() {
            return Err(image_unavailable());
        }
        if !super::image_contract::valid_params(method, &params) {
            return Err(NativeServiceError::new(
                "IMAGE_INVALID_PARAMS",
                "Invalid image request parameters",
            ));
        }
        let (plugin, generation, client) = self.image_context(app_id, Some(permission))?;
        let fields = super::image_contract::selection_fields(method, &params);
        let paths = self
            .image_selections
            .lock()
            .map_err(|_| image_unavailable())?
            .consume(
                &super::image_selection::SelectionScope {
                    frame: frame.into(),
                    generation,
                },
                &fields,
            )?;
        let mut public_tokens = HashMap::new();
        for ((field, index, kind, public_token), path) in fields.into_iter().zip(paths) {
            if !frame_valid()
                || self
                    .current_plugin(app_id, &plugin.version, generation)
                    .is_err()
            {
                return Err(image_unavailable());
            }
            let grant = client
                .private_request("selection", json!({"selectionKind":kind,"path":path}))
                .await?;
            if !grant.as_str().is_some_and(|token| {
                !token.is_empty() && token.len() <= 256 && !token.chars().any(char::is_control)
            }) {
                return Err(image_unavailable());
            }
            if field == "inputTokens" && kind == "file" {
                public_tokens.insert(grant.as_str().unwrap().to_owned(), public_token);
            }
            if let Some(index) = index {
                params[&field][index] = grant;
            } else {
                params[&field] = grant;
            }
        }
        if !frame_valid()
            || self
                .current_plugin(app_id, &plugin.version, generation)
                .is_err()
        {
            return Err(image_unavailable());
        }
        let mut result = client.request(method, params).await?;
        if !frame_valid()
            || self
                .current_plugin(app_id, &plugin.version, generation)
                .is_err()
        {
            return Err(image_unavailable());
        }
        if matches!(method, "image.compress" | "image.convert") {
            for list in ["succeeded", "failed"] {
                if let Some(items) = result.get_mut(list).and_then(Value::as_array_mut) {
                    for item in items {
                        let token = item
                            .get("inputToken")
                            .and_then(Value::as_str)
                            .and_then(|token| public_tokens.get(token))
                            .ok_or_else(|| {
                                NativeServiceError::new(
                                    "IMAGE_SERVICE_RESPONSE_INVALID",
                                    "Invalid image service response",
                                )
                            })?
                            .clone();
                        item["inputToken"] = json!(token);
                    }
                }
            }
        }
        if !super::frame_resource::public_image_value(&result)
            || !client.public_image_value(&result)
        {
            return Err(NativeServiceError::new(
                "IMAGE_SERVICE_RESPONSE_INVALID",
                "Invalid image service response",
            ));
        }
        Ok(result)
    }

    #[cfg(test)]
    pub async fn request(
        &self,
        app_id: &str,
        method: &str,
        params: Value,
    ) -> Result<Value, NativeServiceError> {
        self.request_with_download_dir(app_id, method, params, None)
            .await
    }

    pub async fn request_with_download_dir(
        &self,
        app_id: &str,
        method: &str,
        params: Value,
        download_dir: Option<&Path>,
    ) -> Result<Value, NativeServiceError> {
        self.ensure_host_open()?;
        if manifest_id(app_id) == "com.attson.image" || method.starts_with("image.") {
            return Err(NativeServiceError::new(
                "HOST_PERMISSION_DENIED",
                "Image requests require an authenticated frame",
            ));
        }
        let plugin = self.installed_plugin(app_id)?;
        let permission = required_permission(method)?;
        if !plugin
            .permissions
            .iter()
            .any(|declared| declared == permission)
        {
            return Err(NativeServiceError::new(
                "NATIVE_SERVICE_PERMISSION_DENIED",
                format!("Plugin does not declare {permission}"),
            ));
        }
        let params = if method == "video.media.download" {
            let dir = download_dir.ok_or_else(|| {
                NativeServiceError::new("DOWNLOAD_DIR_UNAVAILABLE", "无法定位系统下载目录")
            })?;
            super::video_host::prepare_download_params(params, dir)
                .map_err(|error| NativeServiceError::new(error.code, error.message))?
        } else {
            params
        };
        let client = self
            .clients
            .lock()
            .map_err(|_| {
                NativeServiceError::new(
                    "NATIVE_SERVICE_STATE_LOCK_FAILED",
                    "Native service state lock failed",
                )
            })?
            .get(app_id)
            .filter(|connected| connected.version == plugin.version)
            .map(|connected| connected.client.clone())
            .ok_or_else(|| {
                NativeServiceError::new(
                    "NATIVE_SERVICE_NOT_CONNECTED",
                    "Native service is not connected for this plugin version",
                )
            })?;
        client.request(method, params).await
    }

    fn installed_plugin(&self, app_id: &str) -> Result<InstalledPlugin, NativeServiceError> {
        let plugin = self
            .store
            .lock()
            .map_err(|_| {
                NativeServiceError::new(
                    "NATIVE_SERVICE_STORE_LOCK_FAILED",
                    "Plugin store lock failed",
                )
            })?
            .list()
            .map_err(|error| NativeServiceError::new(error.code, error.message))?
            .into_iter()
            .find(|plugin| plugin.app_id == app_id)
            .ok_or_else(|| {
                NativeServiceError::new(
                    "NATIVE_SERVICE_PLUGIN_NOT_FOUND",
                    "Installed plugin was not found",
                )
            })?;
        if !plugin.enabled {
            return Err(NativeServiceError::new(
                "NATIVE_SERVICE_PLUGIN_DISABLED",
                "Installed plugin is disabled",
            ));
        }
        Ok(plugin)
    }
}

fn image_unavailable() -> NativeServiceError {
    NativeServiceError::new(
        "IMAGE_SERVICE_NOT_CONNECTED",
        "Image service is unavailable",
    )
}

#[tauri::command]
pub async fn plugin_image_request(
    app_id: String,
    session_id: String,
    method: String,
    params: Value,
    runtime: State<'_, NativeServiceRuntime>,
    auxiliary: State<'_, super::auxiliary_window::AuxiliaryWindowRuntime>,
    window: tauri::WebviewWindow,
) -> Result<Value, NativeServiceError> {
    if manifest_id(&app_id) != "com.attson.image" {
        return Err(image_unavailable());
    }
    runtime
        .image_request(&app_id, &session_id, &method, params, || {
            auxiliary
                .authorize_frame_app(&session_id, window.label(), &app_id)
                .is_ok()
        })
        .await
        .map_err(|error| public_service_error(&app_id, error))
}

#[tauri::command]
pub async fn plugin_image_select(
    app_id: String,
    session_id: String,
    kind: String,
    params: Value,
    app: AppHandle,
    runtime: State<'_, NativeServiceRuntime>,
    auxiliary: State<'_, super::auxiliary_window::AuxiliaryWindowRuntime>,
    window: tauri::WebviewWindow,
) -> Result<Value, NativeServiceError> {
    use tauri_plugin_dialog::DialogExt;
    let valid = || {
        manifest_id(&app_id) == "com.attson.image"
            && auxiliary
                .authorize_frame_app(&session_id, window.label(), &app_id)
                .is_ok()
    };
    if !valid() {
        return Err(image_unavailable());
    }
    let (plugin, generation, _) = runtime.image_context(
        &app_id,
        if kind == "files" || kind == "directory" {
            Some("host.image.process")
        } else {
            None
        },
    )?;
    let invalid =
        || NativeServiceError::new("IMAGE_INVALID_PARAMS", "Invalid image request parameters");
    let (sender, receiver) = oneshot::channel();
    let dialog = app.dialog().file().set_parent(&window);
    let selection_kind = match kind.as_str() {
        "files"
            if params.as_object().is_some_and(|p| {
                p.len() == 1 && p.get("multiple").is_some_and(Value::is_boolean)
            }) =>
        {
            let dialog = dialog.add_filter("Images", &["png", "jpg", "jpeg", "webp"]);
            if params["multiple"] == true {
                dialog.pick_files(move |paths| {
                    let _ = sender.send(paths);
                });
            } else {
                dialog.pick_file(move |path| {
                    let _ = sender.send(path.map(|p| vec![p]));
                });
            }
            "file"
        }
        "directory" if params.as_object().is_some_and(|p| p.is_empty()) => {
            dialog.pick_folder(move |path| {
                let _ = sender.send(path.map(|p| vec![p]));
            });
            "directory"
        }
        "save"
            if params.as_object().is_some_and(|p| {
                p.len() == 1
                    && p.get("suggestedName")
                        .and_then(Value::as_str)
                        .is_some_and(|n| {
                            !n.is_empty()
                                && n.len() <= 255
                                && n != "."
                                && n != ".."
                                && !n.contains(['/', '\\'])
                                && !n.chars().any(char::is_control)
                        })
            }) =>
        {
            dialog
                .set_file_name(params["suggestedName"].as_str().unwrap())
                .save_file(move |path| {
                    let _ = sender.send(path.map(|p| vec![p]));
                });
            "save"
        }
        _ => return Err(invalid()),
    };
    let selected = receiver.await.map_err(|_| image_unavailable())?;
    if !valid()
        || runtime
            .current_plugin(&app_id, &plugin.version, generation)
            .is_err()
    {
        return Err(image_unavailable());
    }
    let Some(selected) = selected else {
        return Ok(json!({"cancelled":true}));
    };
    if selected.is_empty() || selected.len() > 64 {
        return Err(invalid());
    }
    let mut paths = Vec::new();
    let mut names = Vec::new();
    let mut mimes = Vec::new();
    for file in selected {
        let path = file.into_path().map_err(|_| invalid())?;
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| {
                !n.is_empty()
                    && n.len() <= 255
                    && !n.contains(['/', '\\'])
                    && !n.chars().any(char::is_control)
            })
            .ok_or_else(invalid)?
            .to_owned();
        if kind == "files" {
            let mime = match path
                .extension()
                .and_then(|v| v.to_str())
                .map(str::to_ascii_lowercase)
                .as_deref()
            {
                Some("png") => "image/png",
                Some("jpg" | "jpeg") => "image/jpeg",
                Some("webp") => "image/webp",
                _ => return Err(invalid()),
            };
            mimes.push(mime);
        }
        paths.push(path);
        names.push(name);
    }
    let tokens = {
        let mut selections = runtime
            .image_selections
            .lock()
            .map_err(|_| image_unavailable())?;
        if !valid()
            || runtime
                .current_plugin(&app_id, &plugin.version, generation)
                .is_err()
        {
            return Err(image_unavailable());
        }
        selections.issue(
            super::image_selection::SelectionScope {
                frame: session_id.clone(),
                generation,
            },
            selection_kind,
            paths,
        )?
    };
    if kind == "files" {
        Ok(
            json!({"cancelled":false,"files":tokens.into_iter().zip(names).zip(mimes).map(|((token,name),mime)|json!({"token":token,"name":name,"mime":mime})).collect::<Vec<_>>()}),
        )
    } else {
        Ok(json!({"cancelled":false,"token":tokens[0],"name":names[0]}))
    }
}

#[tauri::command]
pub async fn plugin_connect_native_service(
    plugins: State<'_, super::commands::PluginRuntime>,
    app_id: String,
    runtime: State<'_, NativeServiceRuntime>,
) -> Result<(), NativeServiceError> {
    let _guard = plugins.development_guard(&app_id).await;
    runtime.connect(&app_id).await
}

#[tauri::command]
pub async fn plugin_native_service_request(
    app: AppHandle,
    app_id: String,
    method: String,
    params: Value,
    runtime: State<'_, NativeServiceRuntime>,
) -> Result<Value, NativeServiceError> {
    let download_dir = if method == "video.media.download" {
        super::video_host::resolve_download_dir(&app).ok()
    } else {
        None
    };
    runtime
        .request_with_download_dir(&app_id, &method, params, download_dir.as_deref())
        .await
}

#[tauri::command]
pub async fn plugin_disconnect_native_service(
    app_id: String,
    runtime: State<'_, NativeServiceRuntime>,
) -> Result<(), NativeServiceError> {
    runtime.disconnect(&app_id).await
}

#[tauri::command]
pub fn plugin_list_native_service_statuses(
    runtime: State<'_, NativeServiceRuntime>,
) -> Result<Vec<NativeServiceStatus>, NativeServiceError> {
    runtime.statuses()
}

#[derive(Debug, Clone)]
pub struct ServiceLaunchSpec {
    pub endpoint_path: PathBuf,
    pub data_directory: PathBuf,
    pub service_version: String,
}

trait ExternalServiceProcessControl: Send + Sync {
    fn executable_path(&self, pid: u32) -> io::Result<PathBuf>;
    fn terminate(&self, pid: u32) -> io::Result<()>;
    fn is_running(&self, pid: u32) -> io::Result<bool>;
}

struct SystemExternalServiceProcessControl;

#[cfg(target_os = "linux")]
impl ExternalServiceProcessControl for SystemExternalServiceProcessControl {
    fn executable_path(&self, pid: u32) -> io::Result<PathBuf> {
        std::fs::read_link(format!("/proc/{pid}/exe"))
    }

    fn terminate(&self, pid: u32) -> io::Result<()> {
        unix_signal(pid, 15).map(|_| ())
    }

    fn is_running(&self, pid: u32) -> io::Result<bool> {
        unix_process_is_running(pid)
    }
}

#[cfg(target_os = "macos")]
impl ExternalServiceProcessControl for SystemExternalServiceProcessControl {
    fn executable_path(&self, pid: u32) -> io::Result<PathBuf> {
        use std::{ffi::c_void, os::unix::ffi::OsStringExt};

        const PROC_PIDPATHINFO_MAXSIZE: usize = 4096;
        #[link(name = "proc")]
        unsafe extern "C" {
            fn proc_pidpath(pid: i32, buffer: *mut c_void, buffersize: u32) -> i32;
        }
        let mut buffer = vec![0u8; PROC_PIDPATHINFO_MAXSIZE];
        let length =
            unsafe { proc_pidpath(pid as i32, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
        if length <= 0 {
            return Err(io::Error::last_os_error());
        }
        buffer.truncate(length as usize);
        Ok(PathBuf::from(std::ffi::OsString::from_vec(buffer)))
    }

    fn terminate(&self, pid: u32) -> io::Result<()> {
        unix_signal(pid, 15).map(|_| ())
    }

    fn is_running(&self, pid: u32) -> io::Result<bool> {
        unix_process_is_running(pid)
    }
}

#[cfg(unix)]
fn unix_signal(pid: u32, signal: i32) -> io::Result<i32> {
    unsafe extern "C" {
        fn kill(pid: i32, signal: i32) -> i32;
    }
    let result = unsafe { kill(pid as i32, signal) };
    if result == 0 {
        Ok(result)
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(unix)]
fn unix_process_is_running(pid: u32) -> io::Result<bool> {
    match unix_signal(pid, 0) {
        Ok(_) => Ok(true),
        Err(error) if error.raw_os_error() == Some(3) => Ok(false),
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => Ok(true),
        Err(error) => Err(error),
    }
}

#[cfg(target_os = "windows")]
impl ExternalServiceProcessControl for SystemExternalServiceProcessControl {
    fn executable_path(&self, pid: u32) -> io::Result<PathBuf> {
        let command = format!(
            "[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false); (Get-Process -Id {pid} -ErrorAction Stop).Path"
        );
        let output = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", &command])
            .output()?;
        if !output.status.success() {
            return Err(io::Error::other(
                String::from_utf8_lossy(&output.stderr).trim().to_string(),
            ));
        }
        let path = String::from_utf8(output.stdout)
            .map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "process executable path is not valid UTF-8",
                )
            })?
            .trim()
            .to_string();
        if path.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "process executable path is empty",
            ));
        }
        Ok(PathBuf::from(path))
    }

    fn terminate(&self, pid: u32) -> io::Result<()> {
        let status = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                &format!("Stop-Process -Id {pid} -Force -ErrorAction Stop"),
            ])
            .status()?;
        status
            .success()
            .then_some(())
            .ok_or_else(|| io::Error::other("Stop-Process failed"))
    }

    fn is_running(&self, pid: u32) -> io::Result<bool> {
        let status = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                &format!(
                    "if (Get-Process -Id {pid} -ErrorAction SilentlyContinue) {{ exit 0 }} else {{ exit 3 }}"
                ),
            ])
            .status()?;
        match status.code() {
            Some(0) => Ok(true),
            Some(3) => Ok(false),
            _ => Err(io::Error::other("Get-Process failed")),
        }
    }
}

pub trait ServiceProcess: Send {
    fn try_exit(&mut self) -> io::Result<Option<i32>>;

    fn terminate(&mut self) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "service process is not owned by this host",
        ))
    }
}

pub trait ServiceLauncher: Send + Sync {
    fn launch(
        &self,
        spec: &ServiceLaunchSpec,
    ) -> Result<Box<dyn ServiceProcess>, NativeServiceError>;
}

struct CommandServiceLauncher {
    executable: PathBuf,
}

impl CommandServiceLauncher {
    fn new(executable: PathBuf) -> Self {
        Self { executable }
    }
}

impl ServiceLauncher for CommandServiceLauncher {
    fn launch(
        &self,
        spec: &ServiceLaunchSpec,
    ) -> Result<Box<dyn ServiceProcess>, NativeServiceError> {
        let child = Command::new(&self.executable)
            .arg("--endpoint")
            .arg(&spec.endpoint_path)
            .arg("--data-directory")
            .arg(&spec.data_directory)
            .stdin(Stdio::null())
            .spawn()
            .map_err(|error| {
                NativeServiceError::new(
                    "NATIVE_SERVICE_START_FAILED",
                    format!("Cannot start Native service: {error}"),
                )
            })?;
        Ok(Box::new(ChildProcess(child)))
    }
}

struct ChildProcess(Child);

impl ServiceProcess for ChildProcess {
    fn try_exit(&mut self) -> io::Result<Option<i32>> {
        self.0
            .try_wait()
            .map(|status| status.map(|status| status.code().unwrap_or(-1)))
    }

    fn terminate(&mut self) -> io::Result<()> {
        if self.0.try_wait()?.is_none() {
            self.0.kill()?;
            self.0.wait()?;
        }
        Ok(())
    }
}

struct ServiceSupervisor {
    endpoint_path: PathBuf,
    data_directory: PathBuf,
    app_id: String,
    client_id: String,
    service_version: String,
    startup_timeout: StdDuration,
    launcher: Arc<dyn ServiceLauncher>,
    process: Option<Box<dyn ServiceProcess>>,
}

impl ServiceSupervisor {
    fn new(
        endpoint_path: PathBuf,
        data_directory: PathBuf,
        executable: PathBuf,
        app_id: impl Into<String>,
        client_id: impl Into<String>,
        service_version: impl Into<String>,
        startup_timeout: StdDuration,
    ) -> Self {
        Self::with_launcher_for_app(
            endpoint_path,
            data_directory,
            app_id,
            client_id,
            service_version,
            startup_timeout,
            Arc::new(CommandServiceLauncher::new(executable)),
        )
    }

    #[cfg(test)]
    fn with_launcher(
        endpoint_path: PathBuf,
        data_directory: PathBuf,
        client_id: impl Into<String>,
        service_version: impl Into<String>,
        startup_timeout: StdDuration,
        launcher: Arc<dyn ServiceLauncher>,
    ) -> Self {
        Self::with_launcher_for_app(
            endpoint_path,
            data_directory,
            "com.attson.http",
            client_id,
            service_version,
            startup_timeout,
            launcher,
        )
    }

    fn with_launcher_for_app(
        endpoint_path: PathBuf,
        data_directory: PathBuf,
        app_id: impl Into<String>,
        client_id: impl Into<String>,
        service_version: impl Into<String>,
        startup_timeout: StdDuration,
        launcher: Arc<dyn ServiceLauncher>,
    ) -> Self {
        Self {
            endpoint_path,
            data_directory,
            app_id: app_id.into(),
            client_id: client_id.into(),
            service_version: service_version.into(),
            startup_timeout,
            launcher,
            process: None,
        }
    }

    async fn connect(&mut self) -> Result<ServiceClient, NativeServiceError> {
        if self.endpoint_path.exists() {
            match ServiceClient::connect(
                &self.endpoint_path,
                &self.data_directory,
                &self.app_id,
                &self.client_id,
            )
            .await
            {
                Ok(client) => {
                    self.ensure_endpoint_version()?;
                    return Ok(client);
                }
                Err(error) if error.code == "NATIVE_SERVICE_NOT_RUNNING" => {
                    remove_stale_endpoint(&self.endpoint_path, &self.data_directory)?;
                }
                Err(error) => return Err(error),
            }
        }

        let spec = ServiceLaunchSpec {
            endpoint_path: self.endpoint_path.clone(),
            data_directory: self.data_directory.clone(),
            service_version: self.service_version.clone(),
        };
        self.process = Some(self.launcher.launch(&spec)?);
        self.wait_until_ready().await
    }

    async fn connect_managed(
        &mut self,
    ) -> Result<(ServiceClient, Option<Box<dyn ServiceProcess>>), NativeServiceError> {
        let client = self.connect().await?;
        Ok((client, self.process.take()))
    }

    async fn wait_until_ready(&mut self) -> Result<ServiceClient, NativeServiceError> {
        let deadline = Instant::now() + self.startup_timeout;
        loop {
            if self.endpoint_path.exists() {
                match ServiceClient::connect(
                    &self.endpoint_path,
                    &self.data_directory,
                    &self.app_id,
                    &self.client_id,
                )
                .await
                {
                    Ok(client) => {
                        self.ensure_endpoint_version()?;
                        return Ok(client);
                    }
                    Err(error) if error.code == "NATIVE_SERVICE_NOT_RUNNING" => {}
                    Err(error) => return Err(error),
                }
            }
            if let Some(exit_code) = self.process_exit_code()? {
                if self.data_directory.join("service.lock").exists() {
                    self.process = None;
                } else {
                    return Err(NativeServiceError::new(
                        "NATIVE_SERVICE_START_FAILED",
                        format!(
                            "Native service exited before it became ready (status {exit_code})"
                        ),
                    ));
                }
            }
            if Instant::now() >= deadline {
                return Err(NativeServiceError::new(
                    "NATIVE_SERVICE_START_TIMEOUT",
                    "Native service did not become ready before the startup timeout",
                ));
            }
            sleep(READINESS_POLL_INTERVAL).await;
        }
    }

    fn ensure_endpoint_version(&self) -> Result<(), NativeServiceError> {
        let endpoint = read_endpoint(&self.endpoint_path)?;
        if endpoint.service_version != self.service_version {
            return Err(NativeServiceError::new(
                "NATIVE_SERVICE_VERSION_UNSUPPORTED",
                format!(
                    "Native service version {} does not match installed version {}",
                    endpoint.service_version, self.service_version
                ),
            ));
        }
        Ok(())
    }

    fn process_exit_code(&mut self) -> Result<Option<i32>, NativeServiceError> {
        self.process
            .as_mut()
            .map(|process| process.try_exit())
            .transpose()
            .map(|status| status.flatten())
            .map_err(|error| {
                NativeServiceError::new(
                    "NATIVE_SERVICE_START_FAILED",
                    format!("Cannot inspect Native service process: {error}"),
                )
            })
    }
}

fn remove_stale_endpoint(path: &Path, data_directory: &Path) -> Result<(), NativeServiceError> {
    let endpoint = read_endpoint(path)?;
    std::fs::remove_file(path).map_err(|error| {
        NativeServiceError::new(
            "NATIVE_SERVICE_ENDPOINT_WRITE_FAILED",
            format!("Cannot remove stale Native service endpoint: {error}"),
        )
    })?;
    let lease_path = data_directory.join("service.lock");
    if let Ok(lease) = std::fs::read_to_string(&lease_path) {
        if lease.lines().next() == Some(endpoint.token.as_str()) {
            std::fs::remove_file(lease_path).map_err(|error| {
                NativeServiceError::new(
                    "NATIVE_SERVICE_LEASE_FAILED",
                    format!("Cannot remove stale Native service lease: {error}"),
                )
            })?;
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeServiceError {
    pub code: String,
    pub message: String,
    pub retryable: bool,
}

impl NativeServiceError {
    pub(super) fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            retryable: false,
        }
    }
}

impl std::fmt::Display for NativeServiceError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for NativeServiceError {}

pub(super) fn required_permission(method: &str) -> Result<&'static str, NativeServiceError> {
    match method {
        "image.compress" | "image.convert" | "image.exif.read" | "image.exif.strip"
        | "image.ocr.run" | "image.file.preview" | "image.output.write" | "image.blob.begin"
        | "image.blob.append" | "image.blob.finish" | "image.blob.cancel" => {
            Ok("host.image.process")
        }
        "image.capture.capabilities"
        | "image.capture.prepare"
        | "image.capture.commit"
        | "image.capture.ocr"
        | "image.capture.pin"
        | "image.clipboard.copy"
        | "image.capture.shortcut.get"
        | "image.capture.shortcut.set"
        | "image.recording.shortcut.get"
        | "image.recording.shortcut.set"
        | "image.recording.capabilities"
        | "image.recording.prepare"
        | "image.recording.start"
        | "image.recording.pause"
        | "image.recording.resume"
        | "image.recording.stop"
        | "image.recording.cancel"
        | "image.recording.file.begin"
        | "image.recording.file.append"
        | "image.recording.file.finish"
        | "image.recording.file.cancel"
        | "image.recording.save"
        | "image.recording.discard" => Ok("host.image.capture"),
        "http.send" | "http.cancel" => Ok("host.http.request"),
        "stream.open" | "stream.close" | "stream.send" | "stream.snapshot" => {
            Ok("host.http.stream")
        }
        "data.tabs.list"
        | "data.tabs.upsert"
        | "data.tabs.delete"
        | "data.tabs.setActive"
        | "data.history.list"
        | "data.history.insert"
        | "data.history.delete"
        | "data.history.clear"
        | "data.envs.list"
        | "data.envs.upsert"
        | "data.envs.delete"
        | "data.envs.setActive"
        | "data.envs.vars.list"
        | "data.envs.vars.upsert"
        | "data.envs.vars.delete"
        | "data.collections.list"
        | "data.collections.folders.list"
        | "data.collections.requests.list"
        | "data.collections.upsert"
        | "data.collections.folders.upsert"
        | "data.collections.requests.upsert"
        | "data.collections.delete"
        | "data.collections.folders.delete"
        | "data.collections.requests.delete"
        | "data.openapi.import" => Ok("host.http.data"),
        "download.defaultDirectory"
        | "download.settings.get"
        | "download.settings.update"
        | "download.tasks.list"
        | "download.tasks.start"
        | "download.tasks.cancel"
        | "download.tasks.openFolder"
        | "download.tasks.clearCompleted"
        | "download.tasks.delete" => Ok("host.download.tasks"),
        "template.templates.list"
        | "template.templates.load"
        | "template.templates.save"
        | "template.templates.rename"
        | "template.templates.delete"
        | "template.psd.import"
        | "template.assets.import"
        | "template.assets.save"
        | "template.assets.list"
        | "template.assets.delete"
        | "template.batch.sources.register"
        | "template.batch.run"
        | "template.batch.save"
        | "template.settings.get"
        | "template.settings.update" => Ok("host.template.project"),
        "video.douyin.resolve"
        | "video.douyin.extract"
        | "video.xhs.extract"
        | "video.bilibili.extract"
        | "video.youtube.extract"
        | "video.media.download" => Ok("host.video.extract"),
        "network.ping" | "network.ports.check" | "network.dns.resolve" => {
            Ok("host.network.diagnostics")
        }
        "ai.providers.list"
        | "ai.providers.upsert"
        | "ai.providers.delete"
        | "ai.providers.models.fetch"
        | "ai.models.list"
        | "ai.models.upsert"
        | "ai.models.delete"
        | "ai.sessions.list"
        | "ai.sessions.create"
        | "ai.sessions.get"
        | "ai.sessions.update"
        | "ai.sessions.delete"
        | "ai.messages.send"
        | "ai.messages.cancel"
        | "ai.messages.retry"
        | "ai.sessions.export"
        | "ai.config.export"
        | "ai.config.import"
        | "ai.attachments.import" => Ok("host.ai.chat"),
        "clipboard.history.list"
        | "clipboard.history.get"
        | "clipboard.history.pin"
        | "clipboard.history.delete"
        | "clipboard.history.clearUnpinned"
        | "clipboard.history.restore"
        | "clipboard.settings.get"
        | "clipboard.settings.update" => Ok("host.clipboard.history"),
        _ => Err(NativeServiceError::new(
            "NATIVE_SERVICE_METHOD_NOT_FOUND",
            "Native service method is not exposed by the host",
        )),
    }
}

fn data_directory_for(app_data_root: &Path, app_id: &str) -> Result<PathBuf, NativeServiceError> {
    let development = super::development::identity(app_id).is_some();
    let app_id = manifest_id(app_id);
    if matches!(app_id, "" | "." | "..")
        || !app_id
            .bytes()
            .all(|value| value.is_ascii_alphanumeric() || matches!(value, b'.' | b'-'))
    {
        return Err(NativeServiceError::new(
            "NATIVE_SERVICE_APP_ID_INVALID",
            "Native service app ID is invalid",
        ));
    }
    if development {
        return Ok(app_data_root
            .join("development")
            .join("native-services")
            .join(app_id));
    }
    Ok(match app_id {
        "com.attson.http" => app_data_root.join("http"),
        "com.attson.aria2" => app_data_root.join("aria2"),
        "com.attson.clipboard" => app_data_root.join("clipboard"),
        _ => app_data_root.join("native-services").join(app_id),
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Endpoint {
    port: u16,
    token: String,
    service_version: String,
}

struct ServiceLease {
    token: String,
    pid: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ErrorEnvelope {
    code: String,
    message: String,
    retryable: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
enum ServiceReply {
    #[serde(rename = "handshake")]
    Handshake {
        #[serde(rename = "requestId")]
        request_id: String,
    },
    #[serde(rename = "response")]
    Response {
        #[serde(rename = "requestId")]
        request_id: String,
        result: Value,
    },
    #[serde(rename = "error")]
    Error {
        #[serde(rename = "requestId")]
        request_id: String,
        error: ErrorEnvelope,
    },
    #[serde(rename = "event")]
    Event {
        #[serde(flatten)]
        event: serde_json::Map<String, Value>,
    },
}

type PendingResult = Result<Value, NativeServiceError>;

#[derive(Default)]
struct ClientState {
    pending: HashMap<String, oneshot::Sender<PendingResult>>,
    disconnected: Option<NativeServiceError>,
    selection_requests: HashSet<String>,
    confidential_grants: HashSet<String>,
    released_resources: HashSet<String>,
}

impl ClientState {
    fn public_image_value(&self, value: &Value) -> bool {
        let clean = |text: &str| {
            !self
                .confidential_grants
                .iter()
                .any(|grant| text.contains(grant))
        };
        match value {
            Value::String(text) => clean(text),
            Value::Array(items) => items.iter().all(|item| self.public_image_value(item)),
            Value::Object(fields) => fields
                .iter()
                .all(|(key, value)| clean(key) && self.public_image_value(value)),
            _ => true,
        }
    }
}

type SharedClientState = Arc<Mutex<ClientState>>;

#[derive(Clone)]
struct ServiceClient {
    writer: Arc<AsyncMutex<OwnedWriteHalf>>,
    state: SharedClientState,
    events: broadcast::Sender<Value>,
    disconnects: watch::Sender<Option<NativeServiceError>>,
    initial_events: Arc<Mutex<Option<broadcast::Receiver<Value>>>>,
    max_message_bytes: usize,
}

impl ServiceClient {
    async fn connect(
        endpoint_path: &Path,
        data_directory: &Path,
        app_id: &str,
        client_id: &str,
    ) -> Result<Self, NativeServiceError> {
        let app_id = manifest_id(app_id);
        let endpoint = read_endpoint(endpoint_path)?;
        let stream = TcpStream::connect(("127.0.0.1", endpoint.port))
            .await
            .map_err(|error| {
                let code = if error.kind() == std::io::ErrorKind::ConnectionRefused {
                    "NATIVE_SERVICE_NOT_RUNNING"
                } else {
                    "NATIVE_SERVICE_CONNECT_FAILED"
                };
                NativeServiceError::new(code, format!("Cannot connect to Native service: {error}"))
            })?;
        let (reader, mut writer) = stream.into_split();
        let request_id = Uuid::new_v4().to_string();
        write_json_line(
            &mut writer,
            &json!({
                "kind": "request",
                "protocolVersion": 1,
                "appId": app_id,
                "clientId": client_id,
                "requestId": request_id,
                "hostApi": "2.0.0",
                "dataApi": "1.0.0",
                "serviceApi": "1.0.0",
                "dataDirectory": data_directory.to_string_lossy(),
                "token": endpoint.token
            }),
        )
        .await?;

        let mut reader = BufReader::new(reader);
        let mut line = Vec::new();
        let read = timeout(
            Duration::from_secs(10),
            read_service_line(&mut reader, &mut line, app_id == "com.attson.image"),
        )
        .await
        .map_err(|_| {
            NativeServiceError::new(
                "NATIVE_SERVICE_HANDSHAKE_TIMEOUT",
                "Native service handshake timed out",
            )
        })?
        .map_err(|error| {
            NativeServiceError::new(
                "NATIVE_SERVICE_HANDSHAKE_FAILED",
                format!("Cannot read Native service handshake: {error}"),
            )
        })?;
        if read == 0 {
            return Err(disconnected());
        }
        let reply = serde_json::from_slice::<ServiceReply>(&line).map_err(|error| {
            NativeServiceError::new(
                "NATIVE_SERVICE_HANDSHAKE_FAILED",
                if app_id == "com.attson.image" {
                    "Native service handshake is invalid".into()
                } else {
                    format!("Cannot decode Native service handshake: {error}")
                },
            )
        })?;
        match reply {
            ServiceReply::Handshake {
                request_id: response_id,
            } if response_id == request_id => {}
            ServiceReply::Error { error, .. } => {
                return Err(public_service_error(app_id, error.into()))
            }
            _ => {
                return Err(NativeServiceError::new(
                    "NATIVE_SERVICE_HANDSHAKE_FAILED",
                    "Native service returned an unexpected handshake response",
                ));
            }
        }

        let state = Arc::new(Mutex::new(ClientState::default()));
        let (events, initial_events) = broadcast::channel(256);
        let (disconnects, _) = watch::channel(None);
        tokio::spawn(read_replies(
            reader,
            Arc::clone(&state),
            events.clone(),
            disconnects.clone(),
            app_id.to_string(),
        ));
        Ok(Self {
            writer: Arc::new(AsyncMutex::new(writer)),
            state,
            events,
            disconnects,
            initial_events: Arc::new(Mutex::new(Some(initial_events))),
            max_message_bytes: if app_id == "com.attson.image" {
                2 * 1024 * 1024
            } else {
                usize::MAX
            },
        })
    }

    fn subscribe(&self) -> broadcast::Receiver<Value> {
        self.initial_events
            .lock()
            .ok()
            .and_then(|mut receiver| receiver.take())
            .unwrap_or_else(|| self.events.subscribe())
    }

    fn subscribe_disconnect(&self) -> watch::Receiver<Option<NativeServiceError>> {
        self.disconnects.subscribe()
    }

    async fn request(&self, method: &str, params: Value) -> Result<Value, NativeServiceError> {
        let request_timeout = request_timeout(method, &params);
        let request_id = Uuid::new_v4().to_string();
        let request = json!({
            "kind": "request",
            "requestId": request_id,
            "method": method,
            "params": params
        });
        self.send_request(request_id, request, request_timeout)
            .await
    }

    async fn private_request(
        &self,
        kind: &str,
        fields: Value,
    ) -> Result<Value, NativeServiceError> {
        let request_id = Uuid::new_v4().to_string();
        let mut request = fields;
        request["kind"] = json!(kind);
        request["requestId"] = json!(&request_id);
        self.send_request(request_id, request, DEFAULT_REQUEST_TIMEOUT)
            .await
    }

    async fn send_request(
        &self,
        request_id: String,
        request: Value,
        request_timeout: Duration,
    ) -> Result<Value, NativeServiceError> {
        if serde_json::to_vec(&request)
            .map(|b| b.len().saturating_add(1) > self.max_message_bytes)
            .unwrap_or(true)
        {
            return Err(NativeServiceError::new(
                "HOST_MESSAGE_TOO_LARGE",
                "Native service message is too large",
            ));
        }
        let (sender, receiver) = oneshot::channel();
        {
            let mut state = self.state.lock().expect("HTTP client state mutex poisoned");
            if let Some(error) = &state.disconnected {
                return Err(error.clone());
            }
            if request["kind"] == "selection" {
                if state.confidential_grants.len() + state.selection_requests.len() >= 4096 {
                    return Err(image_unavailable());
                }
                state.selection_requests.insert(request_id.clone());
            }
            state.pending.insert(request_id.clone(), sender);
        }
        let _guard = PendingGuard {
            request_id,
            state: Arc::clone(&self.state),
        };
        write_json_line(&mut *self.writer.lock().await, &request).await?;
        match timeout(request_timeout, receiver).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(disconnected()),
            Err(_) => Err(NativeServiceError::new(
                "NATIVE_SERVICE_REQUEST_TIMEOUT",
                "Native service request timed out",
            )),
        }
    }

    fn is_disconnected(&self) -> bool {
        self.state
            .lock()
            .expect("HTTP client state mutex poisoned")
            .disconnected
            .is_some()
    }

    fn public_image_value(&self, value: &Value) -> bool {
        self.state
            .lock()
            .is_ok_and(|state| state.public_image_value(value))
    }
    fn resource_is_live(&self, id: &str) -> bool {
        self.state.lock().is_ok_and(|state| {
            state.disconnected.is_none() && !state.released_resources.contains(id)
        })
    }
}

fn request_timeout(method: &str, params: &Value) -> Duration {
    match method {
        "template.psd.import" => return Duration::from_secs(110),
        "image.ocr.run" | "image.capture.ocr" => return Duration::from_secs(130),
        "image.compress" | "image.convert" | "image.recording.save" => {
            return Duration::from_secs(300)
        }
        "image.capture.prepare" | "image.recording.prepare" | "image.blob.finish" => {
            return Duration::from_secs(60)
        }
        "image.recording.stop" | "image.recording.file.finish" | "image.output.write" => {
            return Duration::from_secs(120)
        }
        _ => {}
    }
    if method == "ai.providers.models.fetch" {
        return Duration::from_secs(130);
    }
    if method == "network.dns.resolve" {
        return Duration::from_secs(30);
    }
    if method == "network.ping" {
        let count = params
            .get("count")
            .and_then(Value::as_u64)
            .unwrap_or(20)
            .clamp(1, 20);
        let timeout_seconds = params
            .get("timeoutSeconds")
            .and_then(Value::as_u64)
            .unwrap_or(30)
            .clamp(1, 30);
        return Duration::from_secs(count * timeout_seconds + 10);
    }
    if method == "network.ports.check" {
        let port_count = network_port_count(params).unwrap_or(1000) as u64;
        let timeout_ms = params
            .get("timeoutMs")
            .and_then(Value::as_u64)
            .unwrap_or(15_000)
            .clamp(200, 15_000);
        let batches = port_count.div_ceil(32);
        return Duration::from_millis(batches * timeout_ms + 10_000);
    }
    if method == "video.media.download" {
        return Duration::from_secs(600);
    }
    if matches!(
        method,
        "video.douyin.resolve"
            | "video.douyin.extract"
            | "video.xhs.extract"
            | "video.bilibili.extract"
            | "video.youtube.extract"
    ) {
        return Duration::from_secs(35);
    }
    if method != "http.send" {
        return DEFAULT_REQUEST_TIMEOUT;
    }
    let seconds = params
        .get("request")
        .and_then(|request| request.get("timeoutSeconds"))
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_REQUEST_TIMEOUT.as_secs())
        .clamp(1, 300);
    Duration::from_secs(seconds + 5)
}

fn network_port_count(params: &Value) -> Option<usize> {
    let spec = params.get("ports")?.as_str()?;
    if spec.is_empty() || spec.len() > 8192 {
        return None;
    }
    let mut ports = HashSet::new();
    for part in spec.split(',') {
        let part = part.trim();
        if part.is_empty() {
            return None;
        }
        let (start, end) = if let Some((start, end)) = part.split_once('-') {
            if end.contains('-') {
                return None;
            }
            (parse_timeout_port(start)?, parse_timeout_port(end)?)
        } else {
            let port = parse_timeout_port(part)?;
            (port, port)
        };
        if start > end {
            return None;
        }
        for port in start..=end {
            ports.insert(port);
            if ports.len() > 1000 {
                return None;
            }
        }
    }
    (!ports.is_empty()).then_some(ports.len())
}

fn parse_timeout_port(value: &str) -> Option<u16> {
    let port = value.trim().parse::<u16>().ok()?;
    (port > 0).then_some(port)
}

impl From<ErrorEnvelope> for NativeServiceError {
    fn from(error: ErrorEnvelope) -> Self {
        Self {
            code: error.code,
            message: error.message,
            retryable: error.retryable,
        }
    }
}

struct PendingGuard {
    request_id: String,
    state: SharedClientState,
}

impl Drop for PendingGuard {
    fn drop(&mut self) {
        self.state
            .lock()
            .expect("HTTP client state mutex poisoned")
            .pending
            .remove(&self.request_id);
    }
}

fn public_service_error(app_id: &str, mut error: NativeServiceError) -> NativeServiceError {
    if manifest_id(app_id) == "com.attson.image" {
        if !super::image_contract::known_error(&error.code)
            && !matches!(
                error.code.as_str(),
                "HOST_PERMISSION_DENIED"
                    | "HOST_MESSAGE_TOO_LARGE"
                    | "HOST_RESOURCE_INVALID"
                    | "NATIVE_SERVICE_NOT_CONNECTED"
                    | "NATIVE_SERVICE_DISCONNECTED"
                    | "NATIVE_SERVICE_REQUEST_TIMEOUT"
            )
        {
            error.code = "IMAGE_SERVICE_FAILED".into();
        }
        error.message = "Native service request failed".into();
    }
    error
}

async fn read_service_line(
    reader: &mut BufReader<tokio::net::tcp::OwnedReadHalf>,
    line: &mut Vec<u8>,
    bounded: bool,
) -> io::Result<usize> {
    if !bounded {
        return reader.read_until(b'\n', line).await;
    }
    let initial = line.len();
    loop {
        let buffer = reader.fill_buf().await?;
        if buffer.is_empty() {
            return Ok(line.len() - initial);
        }
        let take = buffer
            .iter()
            .position(|b| *b == b'\n')
            .map(|i| i + 1)
            .unwrap_or(buffer.len());
        if line.len().saturating_add(take) > 2 * 1024 * 1024 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Native service message is too large",
            ));
        }
        line.extend_from_slice(&buffer[..take]);
        let complete = buffer[take - 1] == b'\n';
        reader.consume(take);
        if complete {
            return Ok(line.len() - initial);
        }
    }
}

async fn read_replies(
    mut reader: BufReader<tokio::net::tcp::OwnedReadHalf>,
    state: SharedClientState,
    events: broadcast::Sender<Value>,
    disconnects: watch::Sender<Option<NativeServiceError>>,
    app_id: String,
) {
    let mut line = Vec::new();
    let disconnect_error = loop {
        line.clear();
        match read_service_line(&mut reader, &mut line, app_id == "com.attson.image").await {
            Ok(0) => break disconnected(),
            Err(error) => {
                break NativeServiceError::new(
                    "NATIVE_SERVICE_DISCONNECTED",
                    format!("Cannot read Native service response: {error}"),
                );
            }
            Ok(_) => {}
        }
        let reply = match serde_json::from_slice::<ServiceReply>(&line) {
            Ok(reply) => reply,
            Err(error) => {
                break NativeServiceError::new(
                    "NATIVE_SERVICE_RESPONSE_INVALID",
                    if app_id == "com.attson.image" {
                        "Native service response is invalid".into()
                    } else {
                        format!("Cannot decode Native service response: {error}")
                    },
                );
            }
        };
        match reply {
            ServiceReply::Response { request_id, result } => {
                let mut state = state.lock().expect("HTTP client state mutex poisoned");
                if app_id == "com.attson.image" && state.selection_requests.remove(&request_id) {
                    if let Some(grant) = result
                        .as_str()
                        .filter(|grant| !grant.is_empty() && grant.len() <= 256)
                    {
                        state.confidential_grants.insert(grant.into());
                    }
                }
                if let Some(sender) = state.pending.remove(&request_id) {
                    let _ = sender.send(Ok(result));
                }
            }
            ServiceReply::Error { request_id, error } => {
                let mut state = state.lock().expect("HTTP client state mutex poisoned");
                state.selection_requests.remove(&request_id);
                let clean = app_id != "com.attson.image"
                    || state
                        .public_image_value(&json!({"code":error.code,"message":error.message}));
                if let Some(sender) = state.pending.remove(&request_id) {
                    let error = if clean {
                        public_service_error(&app_id, error.into())
                    } else {
                        NativeServiceError::new(
                            "IMAGE_SERVICE_RESPONSE_INVALID",
                            "Invalid image service response",
                        )
                    };
                    let _ = sender.send(Err(error));
                }
            }
            ServiceReply::Event { event } => {
                let event = Value::Object(event);
                let wrapped = matches!(app_id.as_str(), "com.attson.image" | "com.attson.ai");
                let event = if wrapped
                    && event.as_object().is_some_and(|v| v.len() == 1)
                {
                    match event.get("event").filter(|v| v.is_object()) {
                        Some(inner) => inner.clone(),
                        None => continue,
                    }
                } else if wrapped {
                    continue;
                } else {
                    event
                };
                let event = if app_id == "com.attson.image" {
                    if !state
                        .lock()
                        .is_ok_and(|state| state.public_image_value(&event))
                    {
                        continue;
                    }
                    match super::image_contract::public_event(event) {
                        Some(event) => event,
                        None => continue,
                    }
                } else {
                    event
                };
                if app_id == "com.attson.image" && event["type"] == "image.resource.release" {
                    if let Some(id) = event["resourceId"].as_str() {
                        state
                            .lock()
                            .expect("HTTP client state mutex poisoned")
                            .released_resources
                            .insert(id.into());
                    }
                }
                let _ = events.send(event);
            }
            ServiceReply::Handshake { .. } => {
                break NativeServiceError::new(
                    "NATIVE_SERVICE_RESPONSE_INVALID",
                    "Unexpected handshake response after connection was established",
                );
            }
        }
    };
    let senders = {
        let mut state = state.lock().expect("HTTP client state mutex poisoned");
        state.disconnected = Some(disconnect_error.clone());
        state.selection_requests.clear();
        state.confidential_grants.clear();
        state.released_resources.clear();
        state
            .pending
            .drain()
            .map(|(_, sender)| sender)
            .collect::<Vec<_>>()
    };
    for sender in senders {
        let _ = sender.send(Err(disconnect_error.clone()));
    }
    disconnects.send_replace(Some(disconnect_error));
}

async fn write_json_line(
    writer: &mut OwnedWriteHalf,
    value: &impl Serialize,
) -> Result<(), NativeServiceError> {
    let mut bytes = serde_json::to_vec(value).map_err(|error| {
        NativeServiceError::new(
            "NATIVE_SERVICE_REQUEST_INVALID",
            format!("Cannot encode Native service request: {error}"),
        )
    })?;
    bytes.push(b'\n');
    writer.write_all(&bytes).await.map_err(|error| {
        NativeServiceError::new(
            "NATIVE_SERVICE_DISCONNECTED",
            format!("Cannot write Native service request: {error}"),
        )
    })
}

fn read_endpoint(path: &Path) -> Result<Endpoint, NativeServiceError> {
    let bytes = std::fs::read(path).map_err(|error| {
        NativeServiceError::new(
            "NATIVE_SERVICE_ENDPOINT_READ_FAILED",
            format!("Cannot read Native service endpoint: {error}"),
        )
    })?;
    let endpoint: Endpoint = serde_json::from_slice(&bytes).map_err(|error| {
        NativeServiceError::new(
            "NATIVE_SERVICE_ENDPOINT_INVALID",
            format!("Cannot decode Native service endpoint: {error}"),
        )
    })?;
    if endpoint.port == 0
        || endpoint.token.trim().is_empty()
        || endpoint.service_version.trim().is_empty()
    {
        return Err(NativeServiceError::new(
            "NATIVE_SERVICE_ENDPOINT_INVALID",
            "Native service endpoint fields are invalid",
        ));
    }
    Ok(endpoint)
}

fn read_service_lease(path: &Path) -> Result<ServiceLease, NativeServiceError> {
    let lease = std::fs::read_to_string(path).map_err(|error| {
        owner_unverified(format!("Cannot read Native service process lease: {error}"))
    })?;
    let mut lines = lease.lines();
    let token = lines.next().unwrap_or_default().trim().to_string();
    let pid = lines
        .next()
        .unwrap_or_default()
        .trim()
        .parse::<u32>()
        .map_err(|_| owner_unverified("Native service process lease has an invalid PID"))?;
    if token.is_empty() || pid == 0 || lines.any(|line| !line.trim().is_empty()) {
        return Err(owner_unverified(
            "Native service process lease fields are invalid",
        ));
    }
    Ok(ServiceLease { token, pid })
}

fn cleanup_stopped_service_files(
    endpoint_path: &Path,
    lock_path: &Path,
    expected_token: &str,
) -> Result<(), NativeServiceError> {
    if endpoint_path.exists() {
        let endpoint = read_endpoint(endpoint_path)?;
        if endpoint.token != expected_token {
            return Err(owner_unverified(
                "Native service endpoint changed while the previous service was stopping",
            ));
        }
        remove_stale_endpoint(
            endpoint_path,
            endpoint_path.parent().ok_or_else(|| {
                NativeServiceError::new(
                    "NATIVE_SERVICE_ENDPOINT_INVALID",
                    "Native service endpoint has no data directory",
                )
            })?,
        )?;
        return Ok(());
    }
    if lock_path.exists() {
        let lease = read_service_lease(lock_path)?;
        if lease.token != expected_token {
            return Err(owner_unverified(
                "Native service process lease changed while the previous service was stopping",
            ));
        }
        std::fs::remove_file(lock_path).map_err(|error| {
            NativeServiceError::new(
                "NATIVE_SERVICE_ENDPOINT_WRITE_FAILED",
                format!("Cannot remove stopped Native service lease: {error}"),
            )
        })?;
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn same_executable_path(left: &Path, right: &Path) -> bool {
    left.to_string_lossy()
        .trim_start_matches(r"\\?\")
        .eq_ignore_ascii_case(right.to_string_lossy().trim_start_matches(r"\\?\"))
}

#[cfg(not(target_os = "windows"))]
fn same_executable_path(left: &Path, right: &Path) -> bool {
    left == right
}

fn owner_unverified(message: impl Into<String>) -> NativeServiceError {
    NativeServiceError::new("NATIVE_SERVICE_OWNER_UNVERIFIED", message)
}

async fn wait_for_external_process_exit(
    processes: &dyn ExternalServiceProcessControl,
    pid: u32,
    stop_timeout: Duration,
) -> Result<(), NativeServiceError> {
    let deadline = Instant::now() + stop_timeout;
    loop {
        if !processes
            .is_running(pid)
            .map_err(|error| stop_failed("Cannot inspect previous Native service", error))?
        {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(NativeServiceError::new(
                "NATIVE_SERVICE_STOP_TIMEOUT",
                "Previous Native service did not stop before the replacement timeout",
            ));
        }
        sleep(READINESS_POLL_INTERVAL).await;
    }
}

fn disconnected() -> NativeServiceError {
    NativeServiceError::new(
        "NATIVE_SERVICE_DISCONNECTED",
        "Native service connection was closed",
    )
}

fn stop_failed(context: &str, error: io::Error) -> NativeServiceError {
    NativeServiceError::new("NATIVE_SERVICE_STOP_FAILED", format!("{context}: {error}"))
}

#[cfg(test)]
mod tests {
    use std::{
        collections::{HashMap, HashSet},
        io,
        path::{Path, PathBuf},
        process::{Command, Stdio},
        sync::{
            atomic::{AtomicBool, AtomicUsize, Ordering},
            Arc, Mutex,
        },
        time::Duration,
    };

    use ed25519_dalek::VerifyingKey;
    use image::{Rgba, RgbaImage};
    use serde_json::{json, Value};
    use sha2::{Digest, Sha256};
    use tempfile::tempdir;
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
        sync::{oneshot, Barrier},
    };

    use super::{
        data_directory_for, disconnected, request_timeout, required_permission,
        wait_for_external_process_exit, ConnectedService, ErrorEnvelope,
        ExternalServiceProcessControl, NativeServiceError, NativeServiceEventSink,
        NativeServiceRuntime, ServiceClient, ServiceLaunchSpec, ServiceLauncher, ServiceProcess,
        ServiceReply, ServiceSupervisor, DEFAULT_REQUEST_TIMEOUT,
    };
    use crate::plugin::{install::PluginStore, package::HostEnvironment};

    include!("native_lifecycle_tests.rs");

    #[tokio::test]
    #[ignore = "runs a locally built, explicitly selected AT.Image development package"]
    async fn development_image_smoke() {
        let path = PathBuf::from(std::env::var_os("ATTOOL_TEST_DEVELOPMENT_PACKAGE").unwrap());
        let directory = tempdir().unwrap();
        let store = PluginStore::open(directory.path().join("plugins")).unwrap();
        let host = crate::plugin::commands::PluginRuntime::p0(store.clone()).unwrap();
        store.set_developer_mode(true).unwrap();
        let preview = host.preview_development(&path).unwrap();
        let app = store
            .activate_development(host.take_development(&preview.token).unwrap())
            .unwrap();
        assert!(store
            .read_entry(&app.app_id, Some("ui/capture.html"))
            .is_ok());
        let runtime = NativeServiceRuntime::with_event_sink(
            store,
            directory.path().into(),
            Arc::new(NoopEventSink),
        );
        assert!(runtime.background_app_ids().unwrap().is_empty());
        runtime.connect(&app.app_id).await.unwrap();
        assert!(runtime.is_connected(&app.app_id));
        assert!(!runtime.is_connected("com.attson.image"));
        let result = runtime
            .image_request(
                &app.app_id,
                "test",
                "image.capture.shortcut.get",
                json!({}),
                || true,
            )
            .await;
        assert!(result.is_ok(), "{result:?}");
        runtime
            .disconnect_for_replacement(&app.app_id)
            .await
            .unwrap();
        assert!(!runtime.is_connected(&app.app_id));
    }

    #[test]
    fn development_data_stays_separate_and_stable_across_builds() {
        let root = Path::new("root");
        let first = format!("dev_{}_com.attson.image", "a".repeat(64));
        let second = format!("dev_{}_com.attson.image", "b".repeat(64));
        assert_ne!(
            data_directory_for(root, &first).unwrap(),
            data_directory_for(root, "com.attson.image").unwrap()
        );
        assert_eq!(
            data_directory_for(root, &first).unwrap(),
            data_directory_for(root, &second).unwrap()
        );
    }

    struct NoopEventSink;

    struct RecordingEventSink {
        sender: tokio::sync::mpsc::UnboundedSender<(String, String, u64, serde_json::Value)>,
    }

    struct RecordingStatusSink {
        states: Arc<Mutex<Vec<String>>>,
    }

    impl NativeServiceEventSink for NoopEventSink {
        fn emit(
            &self,
            _app_id: &str,
            _service_version: &str,
            _generation: u64,
            _event: serde_json::Value,
        ) {
        }
    }

    impl NativeServiceEventSink for RecordingEventSink {
        fn emit(
            &self,
            app_id: &str,
            service_version: &str,
            generation: u64,
            event: serde_json::Value,
        ) {
            let _ = self.sender.send((
                app_id.to_string(),
                service_version.to_string(),
                generation,
                event,
            ));
        }
    }

    impl NativeServiceEventSink for RecordingStatusSink {
        fn emit(
            &self,
            _app_id: &str,
            _service_version: &str,
            _generation: u64,
            _event: serde_json::Value,
        ) {
        }

        fn emit_status(&self, status: &super::NativeServiceStatus) {
            self.states.lock().unwrap().push(status.state.clone());
        }
    }

    struct PanicLauncher;

    struct TestLauncher {
        starts: Arc<AtomicUsize>,
        server: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
    }

    struct TestProcess {
        server: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
    }

    struct ExitedProcess;

    struct ExitingLauncher;

    struct LosingRaceLauncher {
        server: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
    }

    struct MissingWinnerLauncher;

    struct OwnedTestLauncher {
        server: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
        stops: Arc<AtomicUsize>,
    }

    struct OwnedTestProcess {
        server: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
        stops: Arc<AtomicUsize>,
    }

    struct FailingTerminateProcess {
        attempts: Arc<AtomicUsize>,
    }

    struct ExternalTestProcessControl {
        executable: PathBuf,
        running: AtomicBool,
        stops: AtomicUsize,
    }

    impl ExternalServiceProcessControl for ExternalTestProcessControl {
        fn executable_path(&self, _pid: u32) -> io::Result<PathBuf> {
            Ok(self.executable.clone())
        }

        fn terminate(&self, _pid: u32) -> io::Result<()> {
            self.stops.fetch_add(1, Ordering::SeqCst);
            self.running.store(false, Ordering::SeqCst);
            Ok(())
        }

        fn is_running(&self, _pid: u32) -> io::Result<bool> {
            Ok(self.running.load(Ordering::SeqCst))
        }
    }

    impl ServiceLauncher for PanicLauncher {
        fn launch(
            &self,
            _spec: &ServiceLaunchSpec,
        ) -> Result<Box<dyn ServiceProcess>, NativeServiceError> {
            panic!("healthy service must be reused")
        }
    }

    impl ServiceLauncher for TestLauncher {
        fn launch(
            &self,
            spec: &ServiceLaunchSpec,
        ) -> Result<Box<dyn ServiceProcess>, NativeServiceError> {
            self.starts.fetch_add(1, Ordering::SeqCst);
            let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            listener.set_nonblocking(true).unwrap();
            let listener = TcpListener::from_std(listener).unwrap();
            std::fs::create_dir_all(spec.endpoint_path.parent().unwrap()).unwrap();
            std::fs::write(
                &spec.endpoint_path,
                serde_json::to_vec(&json!({
                    "port": listener.local_addr().unwrap().port(),
                    "token": "secret-token",
                    "serviceVersion": spec.service_version
                }))
                .unwrap(),
            )
            .unwrap();
            let data_directory = spec.data_directory.to_string_lossy().to_string();
            *self.server.lock().unwrap() =
                Some(tokio::spawn(fake_service(listener, data_directory)));
            Ok(Box::new(TestProcess {
                server: Arc::clone(&self.server),
            }))
        }
    }

    impl ServiceProcess for TestProcess {
        fn try_exit(&mut self) -> io::Result<Option<i32>> {
            Ok(self
                .server
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|task| task.is_finished())
                .then_some(0))
        }
    }

    impl ServiceProcess for ExitedProcess {
        fn try_exit(&mut self) -> io::Result<Option<i32>> {
            Ok(Some(17))
        }
    }

    impl ServiceLauncher for ExitingLauncher {
        fn launch(
            &self,
            _spec: &ServiceLaunchSpec,
        ) -> Result<Box<dyn ServiceProcess>, NativeServiceError> {
            Ok(Box::new(ExitedProcess))
        }
    }

    impl ServiceLauncher for LosingRaceLauncher {
        fn launch(
            &self,
            spec: &ServiceLaunchSpec,
        ) -> Result<Box<dyn ServiceProcess>, NativeServiceError> {
            std::fs::create_dir_all(&spec.data_directory).unwrap();
            std::fs::write(spec.data_directory.join("service.lock"), "winner-token").unwrap();
            let spec = spec.clone();
            let task = tokio::spawn(async move {
                tokio::task::yield_now().await;
                std::fs::remove_file(spec.data_directory.join("service.lock")).unwrap();
                let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
                std::fs::write(
                    &spec.endpoint_path,
                    serde_json::to_vec(&json!({
                        "port": listener.local_addr().unwrap().port(),
                        "token": "secret-token",
                        "serviceVersion": spec.service_version
                    }))
                    .unwrap(),
                )
                .unwrap();
                fake_service(listener, spec.data_directory.to_string_lossy().to_string()).await;
            });
            *self.server.lock().unwrap() = Some(task);
            Ok(Box::new(ExitedProcess))
        }
    }

    impl ServiceLauncher for MissingWinnerLauncher {
        fn launch(
            &self,
            spec: &ServiceLaunchSpec,
        ) -> Result<Box<dyn ServiceProcess>, NativeServiceError> {
            std::fs::create_dir_all(&spec.data_directory).unwrap();
            std::fs::write(spec.data_directory.join("service.lock"), "missing-winner").unwrap();
            Ok(Box::new(ExitedProcess))
        }
    }

    impl ServiceLauncher for OwnedTestLauncher {
        fn launch(
            &self,
            spec: &ServiceLaunchSpec,
        ) -> Result<Box<dyn ServiceProcess>, NativeServiceError> {
            let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            listener.set_nonblocking(true).unwrap();
            let listener = TcpListener::from_std(listener).unwrap();
            std::fs::create_dir_all(spec.endpoint_path.parent().unwrap()).unwrap();
            std::fs::write(
                &spec.endpoint_path,
                serde_json::to_vec(&json!({
                    "port": listener.local_addr().unwrap().port(),
                    "token": "secret-token",
                    "serviceVersion": spec.service_version
                }))
                .unwrap(),
            )
            .unwrap();
            let data_directory = spec.data_directory.to_string_lossy().to_string();
            *self.server.lock().unwrap() =
                Some(tokio::spawn(fake_service(listener, data_directory)));
            Ok(Box::new(OwnedTestProcess {
                server: Arc::clone(&self.server),
                stops: Arc::clone(&self.stops),
            }))
        }
    }

    impl ServiceProcess for OwnedTestProcess {
        fn try_exit(&mut self) -> io::Result<Option<i32>> {
            Ok(None)
        }

        fn terminate(&mut self) -> io::Result<()> {
            if let Some(server) = self.server.lock().unwrap().take() {
                server.abort();
            }
            self.stops.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    impl ServiceProcess for FailingTerminateProcess {
        fn try_exit(&mut self) -> io::Result<Option<i32>> {
            Ok(None)
        }

        fn terminate(&mut self) -> io::Result<()> {
            self.attempts.fetch_add(1, Ordering::SeqCst);
            Err(io::Error::other("terminate failed"))
        }
    }

    #[test]
    fn maps_exact_image_permissions_and_fails_closed() {
        let process = [
            "image.compress",
            "image.convert",
            "image.exif.read",
            "image.exif.strip",
            "image.ocr.run",
            "image.file.preview",
            "image.output.write",
            "image.blob.begin",
            "image.blob.append",
            "image.blob.finish",
            "image.blob.cancel",
        ];
        let capture = [
            "image.capture.capabilities",
            "image.capture.prepare",
            "image.capture.commit",
            "image.capture.ocr",
            "image.capture.pin",
            "image.clipboard.copy",
            "image.capture.shortcut.get",
            "image.capture.shortcut.set",
            "image.recording.shortcut.get",
            "image.recording.shortcut.set",
            "image.recording.capabilities",
            "image.recording.prepare",
            "image.recording.start",
            "image.recording.pause",
            "image.recording.resume",
            "image.recording.stop",
            "image.recording.cancel",
            "image.recording.file.begin",
            "image.recording.file.append",
            "image.recording.file.finish",
            "image.recording.file.cancel",
            "image.recording.save",
            "image.recording.discard",
        ];
        for method in process {
            assert_eq!(
                required_permission(method).map_err(|e| e.code),
                Ok("host.image.process"),
                "{method}"
            );
        }
        for method in capture {
            assert_eq!(
                required_permission(method).map_err(|e| e.code),
                Ok("host.image.capture"),
                "{method}"
            );
        }
        for method in [
            "image.read",
            "image.capture.unknown",
            "image.selection",
            "resource",
            "selection",
        ] {
            assert!(required_permission(method).is_err());
        }
        assert_eq!(
            data_directory_for(Path::new("/host"), "com.attson.image").unwrap(),
            Path::new("/host/native-services/com.attson.image")
        );
    }

    #[test]
    fn image_timeouts_cover_processing_and_finalization_without_unbounded_calls() {
        for (method, seconds) in [
            ("image.ocr.run", 130),
            ("image.capture.ocr", 130),
            ("image.compress", 300),
            ("image.convert", 300),
            ("image.capture.prepare", 60),
            ("image.recording.stop", 120),
            ("image.blob.append", 30),
            ("image.blob.finish", 60),
            ("image.recording.save", 300),
            ("image.output.write", 120),
        ] {
            assert_eq!(
                request_timeout(method, &json!({})),
                Duration::from_secs(seconds),
                "{method}"
            );
        }
    }

    #[test]
    fn maps_only_declared_http_service_methods_to_permissions() {
        assert_eq!(
            required_permission("http.send").unwrap(),
            "host.http.request"
        );
        assert_eq!(
            required_permission("http.cancel").unwrap(),
            "host.http.request"
        );
        assert_eq!(
            required_permission("stream.open").unwrap(),
            "host.http.stream"
        );
        assert_eq!(
            required_permission("stream.snapshot").unwrap(),
            "host.http.stream"
        );
        assert_eq!(
            required_permission("data.tabs.list").unwrap(),
            "host.http.data"
        );
        assert_eq!(
            required_permission("data.openapi.import").unwrap(),
            "host.http.data"
        );
        assert!(required_permission("http.data.tabs.list").is_err());
        assert!(required_permission("stream.unknown").is_err());
        assert!(required_permission("data.unknown.read").is_err());
    }

    #[test]
    fn maps_only_declared_download_service_methods_to_permissions() {
        for method in [
            "download.defaultDirectory",
            "download.settings.get",
            "download.settings.update",
            "download.tasks.list",
            "download.tasks.start",
            "download.tasks.cancel",
            "download.tasks.openFolder",
            "download.tasks.clearCompleted",
            "download.tasks.delete",
        ] {
            assert_eq!(required_permission(method).unwrap(), "host.download.tasks");
        }
        assert!(required_permission("download.process.spawn").is_err());
        assert!(required_permission("download.settings.reset").is_err());
        assert!(required_permission("download.settings.unknown").is_err());
        assert!(required_permission("download.tasks.unknown").is_err());
    }

    #[test]
    fn maps_only_declared_template_service_methods_to_permissions() {
        for method in [
            "template.templates.list",
            "template.templates.load",
            "template.templates.save",
            "template.templates.rename",
            "template.templates.delete",
            "template.psd.import",
            "template.assets.import",
            "template.assets.save",
            "template.assets.list",
            "template.assets.delete",
            "template.batch.sources.register",
            "template.batch.run",
            "template.batch.save",
            "template.settings.get",
            "template.settings.update",
        ] {
            assert_eq!(
                required_permission(method).unwrap(),
                "host.template.project"
            );
        }
        assert!(required_permission("template.process.spawn").is_err());
        assert!(required_permission("template.batch.unknown").is_err());
        assert!(required_permission("template.settings.reset").is_err());
    }

    #[test]
    fn maps_only_declared_clipboard_service_methods_to_permissions() {
        for method in [
            "clipboard.history.list",
            "clipboard.history.get",
            "clipboard.history.pin",
            "clipboard.history.delete",
            "clipboard.history.clearUnpinned",
            "clipboard.history.restore",
            "clipboard.settings.get",
            "clipboard.settings.update",
        ] {
            assert_eq!(
                required_permission(method).unwrap(),
                "host.clipboard.history"
            );
        }
        assert!(required_permission("clipboard.history.exportDatabase").is_err());
        assert!(required_permission("clipboard.settings.reset").is_err());
    }

    #[test]
    fn maps_only_declared_video_service_methods_to_permissions() {
        for method in [
            "video.douyin.resolve",
            "video.douyin.extract",
            "video.xhs.extract",
            "video.bilibili.extract",
            "video.youtube.extract",
            "video.media.download",
        ] {
            assert_eq!(required_permission(method).unwrap(), "host.video.extract");
        }
        assert_eq!(
            request_timeout("video.media.download", &json!({})),
            Duration::from_secs(600)
        );
        assert!(required_permission("video.process.spawn").is_err());
        assert!(required_permission("video.youtube.download").is_err());
    }

    #[test]
    fn maps_only_declared_network_service_methods_to_permissions() {
        for method in ["network.ping", "network.ports.check", "network.dns.resolve"] {
            assert_eq!(
                required_permission(method).unwrap(),
                "host.network.diagnostics"
            );
        }
        let error = required_permission("network.process.spawn").unwrap_err();
        assert_eq!(error.code, "NATIVE_SERVICE_METHOD_NOT_FOUND");
        assert!(required_permission("network.dns.mx").is_err());
    }

    #[test]
    fn maps_only_declared_ai_service_methods_to_permissions() {
        for method in [
            "ai.providers.list",
            "ai.providers.upsert",
            "ai.providers.delete",
            "ai.providers.models.fetch",
            "ai.models.list",
            "ai.models.upsert",
            "ai.models.delete",
            "ai.sessions.list",
            "ai.sessions.create",
            "ai.sessions.get",
            "ai.sessions.update",
            "ai.sessions.delete",
            "ai.messages.send",
            "ai.messages.cancel",
            "ai.messages.retry",
            "ai.sessions.export",
            "ai.config.export",
            "ai.config.import",
            "ai.attachments.import",
        ] {
            assert_eq!(required_permission(method).unwrap(), "host.ai.chat");
        }
        assert!(required_permission("ai.process.spawn").is_err());
        assert!(required_permission("ai.attachments.readPath").is_err());
    }

    #[test]
    fn maps_native_service_data_directories_without_moving_http_data() {
        let root = Path::new("/tmp/attool-data");
        assert_eq!(
            data_directory_for(root, "com.attson.http").unwrap(),
            root.join("http")
        );
        assert_eq!(
            data_directory_for(root, "com.attson.aria2").unwrap(),
            root.join("aria2")
        );
        assert_eq!(
            data_directory_for(root, "com.attson.template").unwrap(),
            root.join("native-services/com.attson.template")
        );
        assert_eq!(
            data_directory_for(root, "com.attson.clipboard").unwrap(),
            root.join("clipboard")
        );
        assert_eq!(
            data_directory_for(root, "com.attson.ai").unwrap(),
            root.join("native-services").join("com.attson.ai")
        );
        assert_eq!(
            data_directory_for(root, "com.example.service").unwrap(),
            root.join("native-services/com.example.service")
        );
        assert!(data_directory_for(root, "../escaped").is_err());
        assert!(data_directory_for(root, "nested/service").is_err());
    }

    #[test]
    fn gives_ai_model_discovery_enough_time_for_provider_reads() {
        assert_eq!(
            request_timeout("ai.providers.models.fetch", &serde_json::json!({})),
            Duration::from_secs(130)
        );
        assert_eq!(
            request_timeout("ai.sessions.list", &serde_json::json!({})),
            DEFAULT_REQUEST_TIMEOUT
        );
    }

    #[test]
    fn http_request_timeout_respects_the_user_setting() {
        assert_eq!(
            request_timeout(
                "http.send",
                &json!({ "request": { "timeoutSeconds": 300 } })
            ),
            Duration::from_secs(305)
        );
        assert_eq!(
            request_timeout("data.tabs.list", &json!({})),
            DEFAULT_REQUEST_TIMEOUT
        );
    }

    #[test]
    fn template_psd_timeout_allows_packaged_bridge_startup_within_the_sdk_deadline() {
        let budget = request_timeout("template.psd.import", &json!({}));
        assert!(budget >= Duration::from_secs(60));
        assert!(budget < Duration::from_secs(120));
        assert_eq!(
            request_timeout("template.templates.list", &json!({})),
            DEFAULT_REQUEST_TIMEOUT
        );
    }

    #[test]
    fn video_request_timeout_leaves_room_for_the_platform_timeout_response() {
        for method in [
            "video.douyin.resolve",
            "video.douyin.extract",
            "video.xhs.extract",
            "video.bilibili.extract",
            "video.youtube.extract",
        ] {
            assert_eq!(
                request_timeout(method, &json!({})),
                Duration::from_secs(35),
                "{method}"
            );
        }
    }

    #[test]
    fn network_request_timeouts_follow_the_validated_diagnostics_budget() {
        assert_eq!(
            request_timeout(
                "network.ping",
                &json!({ "host": "example.com", "count": 20, "timeoutSeconds": 30 })
            ),
            Duration::from_secs(610)
        );
        assert_eq!(
            request_timeout(
                "network.ports.check",
                &json!({ "host": "example.com", "ports": "80,443", "timeoutMs": 2000 })
            ),
            Duration::from_secs(12)
        );
        assert_eq!(
            request_timeout(
                "network.ports.check",
                &json!({ "host": "example.com", "ports": "1-1000", "timeoutMs": 15000 })
            ),
            Duration::from_secs(490)
        );
        assert_eq!(
            request_timeout("network.dns.resolve", &json!({ "host": "example.com" })),
            Duration::from_secs(30)
        );
    }

    #[tokio::test]
    async fn service_client_handshakes_and_routes_responses_and_events() {
        let directory = tempdir().unwrap();
        let data_directory = directory.path().join("http");
        std::fs::create_dir_all(&data_directory).unwrap();
        let endpoint_path = data_directory.join("service.endpoint.json");
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        std::fs::write(
            &endpoint_path,
            serde_json::to_vec(&json!({
                "port": listener.local_addr().unwrap().port(),
                "token": "secret-token",
                "serviceVersion": "0.1.0-alpha.0"
            }))
            .unwrap(),
        )
        .unwrap();
        let expected_data_directory = data_directory.to_string_lossy().to_string();
        let server = tokio::spawn(fake_service(listener, expected_data_directory.clone()));

        let client = ServiceClient::connect(
            &endpoint_path,
            Path::new(&expected_data_directory),
            "com.attson.http",
            "attool-test",
        )
        .await
        .unwrap();
        let mut events = client.subscribe();
        let result = client.request("data.tabs.list", json!({})).await.unwrap();

        assert_eq!(result, json!([{"id": "tab-1"}]));
        assert_eq!(
            events.recv().await.unwrap(),
            json!({
                "sessionId": "session-1",
                "generation": 3,
                "message": { "kind": "open", "atMs": 1, "status": 200, "headers": [] }
            })
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn service_client_uses_the_requested_app_identity() {
        let directory = tempdir().unwrap();
        let data_directory = directory.path().join("aria2");
        std::fs::create_dir_all(&data_directory).unwrap();
        let endpoint_path = data_directory.join("service.endpoint.json");
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        std::fs::write(
            &endpoint_path,
            serde_json::to_vec(&json!({
                "port": listener.local_addr().unwrap().port(),
                "token": "secret-token",
                "serviceVersion": "0.1.0-alpha.0"
            }))
            .unwrap(),
        )
        .unwrap();
        let expected_data_directory = data_directory.to_string_lossy().to_string();
        let server = tokio::spawn(fake_service_for_app(
            listener,
            expected_data_directory.clone(),
            "com.attson.aria2",
        ));

        let client = ServiceClient::connect(
            &endpoint_path,
            Path::new(&expected_data_directory),
            "com.attson.aria2",
            "attool-test",
        )
        .await
        .unwrap();
        assert_eq!(
            client
                .request("download.tasks.list", json!({}))
                .await
                .unwrap(),
            json!([{"id": "tab-1"}])
        );
        server.await.unwrap();
    }

    #[test]
    fn preserves_domain_errors_returned_by_native_services() {
        let error: NativeServiceError = ErrorEnvelope {
            code: "HTTP_SERVICE_BAD_REQUEST".to_string(),
            message: "Invalid URL".to_string(),
            retryable: false,
        }
        .into();

        assert_eq!(error.code, "HTTP_SERVICE_BAD_REQUEST");
        assert_eq!(error.message, "Invalid URL");
    }

    #[test]
    fn decodes_download_events_without_an_http_stream_envelope() {
        let reply: ServiceReply = serde_json::from_value(json!({
            "kind": "event",
            "id": "download-1",
            "status": "running",
            "progress": 25
        }))
        .unwrap();

        let ServiceReply::Event { event } = reply else {
            panic!("expected an event reply");
        };
        assert_eq!(event["id"], "download-1");
        assert_eq!(event["status"], "running");
        assert_eq!(event["progress"], 25);
    }

    #[tokio::test]
    async fn forwards_ai_events_without_the_service_wire_envelope() {
        use super::{read_replies, ClientState};
        use tokio::{net::TcpStream, sync::{broadcast, watch}, time::timeout};
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
        let (mut server, _) = listener.accept().await.unwrap();
        let (reader, _writer) = client.into_split();
        let (events, mut received) = broadcast::channel(8);
        let (disconnects, _) = watch::channel(None);
        let task = tokio::spawn(read_replies(
            BufReader::new(reader), Arc::new(Mutex::new(ClientState::default())),
            events, disconnects, "com.attson.ai".into(),
        ));
        let event = json!({"type":"ai.message.delta","sessionId":"session-1",
            "messageId":"message-1","sequence":1,"text":"streamed text"});
        for frame in [
            json!({"kind":"event","event":event,"unexpected":"field"}),
            json!({"kind":"event","event":event}),
        ] {
            server.write_all(format!("{frame}\n").as_bytes()).await.unwrap();
        }
        let actual = timeout(Duration::from_secs(2), received.recv()).await.unwrap().unwrap();
        task.abort();
        assert_eq!(actual, event);
    }

    #[tokio::test]
    async fn supervisor_reuses_a_healthy_service_with_the_installed_version() {
        let directory = tempdir().unwrap();
        let data_directory = directory.path().join("http");
        std::fs::create_dir_all(&data_directory).unwrap();
        let endpoint_path = data_directory.join("service.endpoint.json");
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        std::fs::write(
            &endpoint_path,
            serde_json::to_vec(&json!({
                "port": listener.local_addr().unwrap().port(),
                "token": "secret-token",
                "serviceVersion": "0.1.0-alpha.0"
            }))
            .unwrap(),
        )
        .unwrap();
        let expected_data_directory = data_directory.to_string_lossy().to_string();
        let server = tokio::spawn(fake_service(listener, expected_data_directory.clone()));
        let mut supervisor = ServiceSupervisor::with_launcher(
            endpoint_path,
            data_directory,
            "attool-test",
            "0.1.0-alpha.0",
            Duration::from_secs(1),
            Arc::new(PanicLauncher),
        );

        let client = supervisor.connect().await.unwrap();
        assert_eq!(
            client.request("data.tabs.list", json!({})).await.unwrap(),
            json!([{"id": "tab-1"}])
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn supervisor_starts_the_installed_service_and_waits_until_ready() {
        let directory = tempdir().unwrap();
        let data_directory = directory.path().join("http");
        let endpoint_path = data_directory.join("service.endpoint.json");
        let starts = Arc::new(AtomicUsize::new(0));
        let server = Arc::new(Mutex::new(None));
        let mut supervisor = ServiceSupervisor::with_launcher(
            endpoint_path,
            data_directory,
            "attool-test",
            "0.1.0-alpha.0",
            Duration::from_secs(1),
            Arc::new(TestLauncher {
                starts: Arc::clone(&starts),
                server: Arc::clone(&server),
            }),
        );

        let client = supervisor.connect().await.unwrap();
        assert_eq!(starts.load(Ordering::SeqCst), 1);
        assert_eq!(
            client.request("data.tabs.list", json!({})).await.unwrap(),
            json!([{"id": "tab-1"}])
        );
        server.lock().unwrap().take().unwrap().await.unwrap();
    }

    #[tokio::test]
    async fn supervisor_returns_owned_process_for_version_takeover() {
        let directory = tempdir().unwrap();
        let data_directory = directory.path().join("http");
        let server = Arc::new(Mutex::new(None));
        let stops = Arc::new(AtomicUsize::new(0));
        let mut supervisor = ServiceSupervisor::with_launcher(
            data_directory.join("service.endpoint.json"),
            data_directory,
            "attool-test",
            "0.1.0-alpha.0",
            Duration::from_secs(1),
            Arc::new(OwnedTestLauncher {
                server: Arc::clone(&server),
                stops: Arc::clone(&stops),
            }),
        );

        let (_client, mut process) = supervisor.connect_managed().await.unwrap();
        process.as_mut().unwrap().terminate().unwrap();

        assert_eq!(stops.load(Ordering::SeqCst), 1);
        assert!(server.lock().unwrap().is_none());
    }

    #[tokio::test]
    async fn supervisor_replaces_a_dead_endpoint_from_an_older_service_version() {
        let directory = tempdir().unwrap();
        let data_directory = directory.path().join("http");
        let endpoint_path = data_directory.join("service.endpoint.json");
        std::fs::create_dir_all(&data_directory).unwrap();
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let dead_port = listener.local_addr().unwrap().port();
        drop(listener);
        std::fs::write(
            &endpoint_path,
            serde_json::to_vec(&json!({
                "port": dead_port,
                "token": "stale-token",
                "serviceVersion": "0.0.1"
            }))
            .unwrap(),
        )
        .unwrap();
        std::fs::write(data_directory.join("service.lock"), "stale-token\n123").unwrap();
        let starts = Arc::new(AtomicUsize::new(0));
        let server = Arc::new(Mutex::new(None));
        let mut supervisor = ServiceSupervisor::with_launcher(
            endpoint_path,
            data_directory,
            "attool-test",
            "0.1.0-alpha.0",
            Duration::from_secs(1),
            Arc::new(TestLauncher {
                starts: Arc::clone(&starts),
                server: Arc::clone(&server),
            }),
        );

        let client = supervisor.connect().await.unwrap();
        assert_eq!(starts.load(Ordering::SeqCst), 1);
        assert_eq!(
            client.request("data.tabs.list", json!({})).await.unwrap(),
            json!([{"id": "tab-1"}])
        );
        server.lock().unwrap().take().unwrap().await.unwrap();
    }

    #[tokio::test]
    async fn supervisor_reports_a_service_that_exits_before_readiness() {
        let directory = tempdir().unwrap();
        let data_directory = directory.path().join("http");
        let mut supervisor = ServiceSupervisor::with_launcher(
            data_directory.join("service.endpoint.json"),
            data_directory,
            "attool-test",
            "0.1.0-alpha.0",
            Duration::from_secs(1),
            Arc::new(ExitingLauncher),
        );

        let error = match supervisor.connect().await {
            Ok(_) => panic!("exited service must not produce a client"),
            Err(error) => error,
        };

        assert_eq!(error.code, "NATIVE_SERVICE_START_FAILED");
        assert!(error.message.contains("17"));
    }

    #[tokio::test]
    async fn supervisor_startup_race_loser_waits_for_the_winning_service() {
        let directory = tempdir().unwrap();
        let data_directory = directory.path().join("http");
        let server = Arc::new(Mutex::new(None));
        let mut supervisor = ServiceSupervisor::with_launcher(
            data_directory.join("service.endpoint.json"),
            data_directory,
            "attool-test",
            "0.1.0-alpha.0",
            Duration::from_secs(1),
            Arc::new(LosingRaceLauncher {
                server: Arc::clone(&server),
            }),
        );

        let client = supervisor.connect().await.unwrap();
        assert_eq!(
            client.request("data.tabs.list", json!({})).await.unwrap(),
            json!([{"id": "tab-1"}])
        );
        server.lock().unwrap().take().unwrap().await.unwrap();
    }

    #[tokio::test]
    async fn supervisor_startup_race_without_a_winner_respects_the_timeout() {
        let directory = tempdir().unwrap();
        let data_directory = directory.path().join("http");
        let mut supervisor = ServiceSupervisor::with_launcher(
            data_directory.join("service.endpoint.json"),
            data_directory,
            "attool-test",
            "0.1.0-alpha.0",
            Duration::from_millis(50),
            Arc::new(MissingWinnerLauncher),
        );

        let error = match supervisor.connect().await {
            Ok(_) => panic!("missing winner must not produce a client"),
            Err(error) => error,
        };

        assert_eq!(error.code, "NATIVE_SERVICE_START_TIMEOUT");
    }

    #[tokio::test]
    async fn runtime_rejects_a_tampered_native_service_before_connecting() {
        let directory = tempdir().unwrap();
        let store_root = directory.path().join("plugins");
        let store = native_service_store(&store_root, b"tampered-service", b"signed-service");
        let runtime = NativeServiceRuntime::with_event_sink(
            store,
            directory.path().to_path_buf(),
            Arc::new(NoopEventSink),
        );

        let error = runtime.connect("com.attson.http").await.unwrap_err();

        assert_eq!(error.code, "NATIVE_SERVICE_BINARY_HASH_MISMATCH");
        assert!(!directory.path().join("http/service.endpoint.json").exists());
        let status = runtime.status_for("com.attson.http").unwrap();
        assert_eq!(status.state, "unavailable");
        assert_eq!(
            status.error_code.as_deref(),
            Some("NATIVE_SERVICE_BINARY_HASH_MISMATCH")
        );
        assert!(!status
            .correlation_id
            .as_deref()
            .unwrap_or_default()
            .is_empty());
    }

    #[tokio::test]
    async fn runtime_applies_download_permissions_before_service_dispatch() {
        let directory = tempdir().unwrap();
        let store_root = directory.path().join("plugins");
        let store = native_service_store_for(
            &store_root,
            "com.attson.aria2",
            &["host.download.tasks"],
            b"signed-service",
            b"signed-service",
        );
        let runtime = NativeServiceRuntime::with_event_sink(
            store,
            directory.path().to_path_buf(),
            Arc::new(NoopEventSink),
        );

        let allowed = runtime
            .request("com.attson.aria2", "download.tasks.list", json!({}))
            .await
            .unwrap_err();
        assert_eq!(allowed.code, "NATIVE_SERVICE_NOT_CONNECTED");

        let denied = runtime
            .request("com.attson.aria2", "download.process.spawn", json!({}))
            .await
            .unwrap_err();
        assert_eq!(denied.code, "NATIVE_SERVICE_METHOD_NOT_FOUND");
    }

    #[tokio::test]
    async fn runtime_connects_requests_and_forwards_events_for_the_plugin() {
        let directory = tempdir().unwrap();
        let store_root = directory.path().join("plugins");
        let store = native_service_store(&store_root, b"signed-service", b"signed-service");
        let data_directory = directory.path().join("http");
        std::fs::create_dir_all(&data_directory).unwrap();
        let endpoint_path = data_directory.join("service.endpoint.json");
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        std::fs::write(
            &endpoint_path,
            serde_json::to_vec(&json!({
                "port": listener.local_addr().unwrap().port(),
                "token": "secret-token",
                "serviceVersion": "0.1.0-alpha.0"
            }))
            .unwrap(),
        )
        .unwrap();
        let expected_data_directory = data_directory.to_string_lossy().to_string();
        let server = tokio::spawn(fake_service(listener, expected_data_directory));
        let (event_sender, mut event_receiver) = tokio::sync::mpsc::unbounded_channel();
        let runtime = NativeServiceRuntime::with_event_sink(
            store,
            directory.path().to_path_buf(),
            Arc::new(RecordingEventSink {
                sender: event_sender,
            }),
        );

        runtime.connect("com.attson.http").await.unwrap();
        let current_generation = runtime
            .clients
            .lock()
            .unwrap()
            .get("com.attson.http")
            .unwrap()
            .generation;
        assert!(runtime.accepts_live_connection(
            "com.attson.http",
            "0.1.0-alpha.0",
            current_generation
        ));
        assert!(!runtime.accepts_live_connection("com.attson.http", "0.2.0", current_generation));
        assert!(!runtime.accepts_live_connection(
            "com.attson.http",
            "0.1.0-alpha.0",
            current_generation + 1
        ));
        let result = runtime
            .request("com.attson.http", "data.tabs.list", json!({}))
            .await
            .unwrap();
        let (app_id, service_version, generation, event) = event_receiver.recv().await.unwrap();

        assert_eq!(result, json!([{"id": "tab-1"}]));
        assert_eq!(app_id, "com.attson.http");
        assert_eq!(service_version, "0.1.0-alpha.0");
        assert_eq!(generation, current_generation);
        assert_eq!(event["sessionId"], "session-1");
        runtime.disconnect("com.attson.http").await.unwrap();
        assert!(!runtime.accepts_connection(&app_id, &service_version, generation));
        assert!(!runtime.accepts_live_connection(&app_id, &service_version, generation));
        server.await.unwrap();
    }

    #[test]
    fn runtime_selects_only_enabled_background_services() {
        let directory = tempdir().unwrap();
        let store_root = directory.path().join("plugins");
        let store = native_service_store(&store_root, b"signed-service", b"signed-service");
        let connection = rusqlite::Connection::open(store_root.join("registry.sqlite3")).unwrap();
        let metadata = json!({
            "entry": "native/service",
            "version": "0.1.0-alpha.0",
            "sha256": hex::encode(Sha256::digest(b"signed-service")),
            "protocolVersion": 1,
            "lifecycle": "background"
        });
        connection
            .execute(
                "UPDATE installed_plugins SET native_service_json = ?1 WHERE app_id = ?2",
                rusqlite::params![metadata.to_string(), "com.attson.http"],
            )
            .unwrap();
        drop(connection);
        let runtime = NativeServiceRuntime::with_event_sink(
            store,
            directory.path().to_path_buf(),
            Arc::new(NoopEventSink),
        );

        assert_eq!(runtime.background_app_ids().unwrap(), ["com.attson.http"]);
        runtime
            .store
            .lock()
            .unwrap()
            .set_enabled("com.attson.http", false)
            .unwrap();
        assert!(runtime.background_app_ids().unwrap().is_empty());
    }

    #[tokio::test]
    async fn concurrent_connects_for_one_app_reuse_one_service_connection() {
        let directory = tempdir().unwrap();
        let store_root = directory.path().join("plugins");
        let store = native_service_store(&store_root, b"signed-service", b"signed-service");
        let data_directory = directory.path().join("http");
        std::fs::create_dir_all(&data_directory).unwrap();
        let endpoint_path = data_directory.join("service.endpoint.json");
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        std::fs::write(
            &endpoint_path,
            serde_json::to_vec(&json!({
                "port": listener.local_addr().unwrap().port(),
                "token": "secret-token",
                "serviceVersion": "0.1.0-alpha.0"
            }))
            .unwrap(),
        )
        .unwrap();
        let server = tokio::spawn(fake_service(
            listener,
            data_directory.to_string_lossy().to_string(),
        ));
        let runtime = NativeServiceRuntime::with_event_sink(
            store,
            directory.path().to_path_buf(),
            Arc::new(NoopEventSink),
        );

        tokio::time::timeout(Duration::from_secs(10), async {
            let (first, second) = tokio::join!(
                runtime.connect("com.attson.http"),
                runtime.connect("com.attson.http")
            );
            first.unwrap();
            second.unwrap();
            runtime
                .request("com.attson.http", "data.tabs.list", json!({}))
                .await
                .unwrap();
            server.await.unwrap();
        })
        .await
        .expect("same-app connects should complete within the caller budget");
    }

    #[tokio::test]
    async fn connects_for_different_apps_reach_their_services_in_parallel() {
        let directory = tempdir().unwrap();
        let store_root = directory.path().join("plugins");
        let _ = native_service_store_for(
            &store_root,
            "com.attson.http",
            &["host.http.request", "host.http.stream", "host.http.data"],
            b"signed-http-service",
            b"signed-http-service",
        );
        let store = native_service_store_for(
            &store_root,
            "com.attson.aria2",
            &["host.download.tasks"],
            b"signed-aria2-service",
            b"signed-aria2-service",
        );
        let barrier = Arc::new(Barrier::new(2));
        let mut servers = Vec::new();
        for (app_id, data_directory) in [
            ("com.attson.http", directory.path().join("http")),
            ("com.attson.aria2", directory.path().join("aria2")),
        ] {
            std::fs::create_dir_all(&data_directory).unwrap();
            let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
            std::fs::write(
                data_directory.join("service.endpoint.json"),
                serde_json::to_vec(&json!({
                    "port": listener.local_addr().unwrap().port(),
                    "token": "secret-token",
                    "serviceVersion": "0.1.0-alpha.0"
                }))
                .unwrap(),
            )
            .unwrap();
            servers.push(tokio::spawn(fake_service_for_app_with_barrier(
                listener,
                data_directory.to_string_lossy().to_string(),
                app_id,
                Arc::clone(&barrier),
            )));
        }
        let runtime = NativeServiceRuntime::with_event_sink(
            store,
            directory.path().to_path_buf(),
            Arc::new(NoopEventSink),
        );

        tokio::time::timeout(Duration::from_secs(10), async {
            let (http, aria2) = tokio::join!(
                runtime.connect("com.attson.http"),
                runtime.connect("com.attson.aria2")
            );
            http.unwrap();
            aria2.unwrap();
            let (http_result, aria2_result) = tokio::join!(
                runtime.request("com.attson.http", "data.tabs.list", json!({})),
                runtime.request("com.attson.aria2", "download.tasks.list", json!({}))
            );
            http_result.unwrap();
            aria2_result.unwrap();
            for server in servers {
                server.await.unwrap();
            }
        })
        .await
        .expect("different apps should not be serialized by a global connect lock");
    }

    #[tokio::test]
    async fn disconnect_terminates_only_the_host_owned_process_and_allows_retry() {
        let directory = tempdir().unwrap();
        let store_root = directory.path().join("plugins");
        let store = native_service_store(&store_root, b"signed-service", b"signed-service");
        let data_directory = directory.path().join("http");
        std::fs::create_dir_all(&data_directory).unwrap();
        let endpoint_path = data_directory.join("service.endpoint.json");
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        std::fs::write(
            &endpoint_path,
            serde_json::to_vec(&json!({
                "port": listener.local_addr().unwrap().port(),
                "token": "secret-token",
                "serviceVersion": "0.1.0-alpha.0"
            }))
            .unwrap(),
        )
        .unwrap();
        let server = Arc::new(Mutex::new(Some(tokio::spawn(fake_service(
            listener,
            data_directory.to_string_lossy().to_string(),
        )))));
        let client = ServiceClient::connect(
            &endpoint_path,
            &data_directory,
            "com.attson.http",
            "attool-test",
        )
        .await
        .unwrap();
        let stops = Arc::new(AtomicUsize::new(0));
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
                process: Some(Box::new(OwnedTestProcess {
                    server: Arc::clone(&server),
                    stops: Arc::clone(&stops),
                })),
            },
        );
        assert!(runtime.is_connected("com.attson.http"));

        runtime.disconnect("com.attson.http").await.unwrap();

        assert_eq!(stops.load(Ordering::SeqCst), 1);
        assert!(!runtime.is_connected("com.attson.http"));
        assert!(runtime.clients.lock().unwrap().is_empty());
        let error = runtime
            .request("com.attson.http", "data.tabs.list", json!({}))
            .await
            .unwrap_err();
        assert_eq!(error.code, "NATIVE_SERVICE_NOT_CONNECTED");
        runtime.disconnect("com.attson.http").await.unwrap();
    }

    #[tokio::test]
    async fn replacement_stops_a_signed_service_left_by_the_previous_host() {
        let directory = tempdir().unwrap();
        let store_root = directory.path().join("plugins");
        let store = native_service_store(&store_root, b"signed-service", b"signed-service");
        let service_path = store_root.join("apps/com.attson.http/0.1.0-alpha.0/native/service");
        let data_directory = directory.path().join("http");
        std::fs::create_dir_all(&data_directory).unwrap();
        let endpoint_path = data_directory.join("service.endpoint.json");
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        write_test_endpoint(&endpoint_path, listener.local_addr().unwrap().port());
        std::fs::write(data_directory.join("service.lock"), "secret-token\n4242").unwrap();
        let server = tokio::spawn(fake_service(
            listener,
            data_directory.to_string_lossy().to_string(),
        ));
        let client = ServiceClient::connect(
            &endpoint_path,
            &data_directory,
            "com.attson.http",
            "attool-test",
        )
        .await
        .unwrap();
        let process_control = Arc::new(ExternalTestProcessControl {
            executable: service_path,
            running: AtomicBool::new(true),
            stops: AtomicUsize::new(0),
        });
        let runtime = NativeServiceRuntime::with_process_control(
            store,
            directory.path().to_path_buf(),
            Arc::new(NoopEventSink),
            process_control.clone(),
        );
        runtime.clients.lock().unwrap().insert(
            "com.attson.http".to_string(),
            ConnectedService {
                version: "0.1.0-alpha.0".to_string(),
                generation: 1,
                client,
                process: None,
            },
        );

        runtime
            .disconnect_for_replacement("com.attson.http")
            .await
            .unwrap();

        assert_eq!(process_control.stops.load(Ordering::SeqCst), 1);
        assert!(!endpoint_path.exists());
        assert!(!data_directory.join("service.lock").exists());
        assert!(!runtime.is_connected("com.attson.http"));
        server.abort();
    }

    #[tokio::test]
    async fn replacement_cleans_stale_state_for_a_dead_old_service_version() {
        let directory = tempdir().unwrap();
        let store_root = directory.path().join("plugins");
        let store = native_service_store(&store_root, b"signed-service", b"signed-service");
        let service_path = store_root.join("apps/com.attson.http/0.1.0-alpha.0/native/service");
        let data_directory = directory.path().join("http");
        std::fs::create_dir_all(&data_directory).unwrap();
        let endpoint_path = data_directory.join("service.endpoint.json");
        std::fs::write(
            &endpoint_path,
            serde_json::to_vec(&json!({
                "port": 9,
                "token": "secret-token",
                "serviceVersion": "0.0.9"
            }))
            .unwrap(),
        )
        .unwrap();
        let lock_path = data_directory.join("service.lock");
        std::fs::write(&lock_path, "secret-token\n4242").unwrap();
        let process_control = Arc::new(ExternalTestProcessControl {
            executable: service_path,
            running: AtomicBool::new(false),
            stops: AtomicUsize::new(0),
        });
        let runtime = NativeServiceRuntime::with_process_control(
            store,
            directory.path().to_path_buf(),
            Arc::new(NoopEventSink),
            process_control.clone(),
        );

        runtime
            .disconnect_for_replacement("com.attson.http")
            .await
            .unwrap();

        assert_eq!(process_control.stops.load(Ordering::SeqCst), 0);
        assert!(!endpoint_path.exists());
        assert!(!lock_path.exists());
    }

    #[tokio::test]
    async fn replacement_refuses_to_stop_an_external_service_owner() {
        let directory = tempdir().unwrap();
        let store_root = directory.path().join("plugins");
        let store = native_service_store(&store_root, b"signed-service", b"signed-service");
        let external_executable = directory.path().join("standalone-service");
        std::fs::write(&external_executable, b"standalone-service").unwrap();
        let data_directory = directory.path().join("http");
        std::fs::create_dir_all(&data_directory).unwrap();
        let endpoint_path = data_directory.join("service.endpoint.json");
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        write_test_endpoint(&endpoint_path, listener.local_addr().unwrap().port());
        std::fs::write(data_directory.join("service.lock"), "secret-token\n4242").unwrap();
        let server = tokio::spawn(fake_service(
            listener,
            data_directory.to_string_lossy().to_string(),
        ));
        let client = ServiceClient::connect(
            &endpoint_path,
            &data_directory,
            "com.attson.http",
            "attool-test",
        )
        .await
        .unwrap();
        let process_control = Arc::new(ExternalTestProcessControl {
            executable: external_executable,
            running: AtomicBool::new(true),
            stops: AtomicUsize::new(0),
        });
        let runtime = NativeServiceRuntime::with_process_control(
            store,
            directory.path().to_path_buf(),
            Arc::new(NoopEventSink),
            process_control.clone(),
        );
        runtime.clients.lock().unwrap().insert(
            "com.attson.http".to_string(),
            ConnectedService {
                version: "0.1.0-alpha.0".to_string(),
                generation: 1,
                client,
                process: None,
            },
        );

        let error = runtime
            .disconnect_for_replacement("com.attson.http")
            .await
            .unwrap_err();

        assert_eq!(error.code, "NATIVE_SERVICE_OWNER_UNVERIFIED");
        assert_eq!(process_control.stops.load(Ordering::SeqCst), 0);
        assert!(endpoint_path.exists());
        assert!(runtime.is_connected("com.attson.http"));
        server.abort();
    }

    #[tokio::test]
    async fn replacement_rejects_mismatched_tokens_and_invalid_pids_without_stopping() {
        for lease in ["other-token\n4242", "secret-token\nnot-a-pid"] {
            let directory = tempdir().unwrap();
            let store_root = directory.path().join("plugins");
            let store = native_service_store(&store_root, b"signed-service", b"signed-service");
            let service_path = store_root.join("apps/com.attson.http/0.1.0-alpha.0/native/service");
            let data_directory = directory.path().join("http");
            std::fs::create_dir_all(&data_directory).unwrap();
            write_test_endpoint(&data_directory.join("service.endpoint.json"), 9);
            std::fs::write(data_directory.join("service.lock"), lease).unwrap();
            let process_control = Arc::new(ExternalTestProcessControl {
                executable: service_path,
                running: AtomicBool::new(true),
                stops: AtomicUsize::new(0),
            });
            let runtime = NativeServiceRuntime::with_process_control(
                store,
                directory.path().to_path_buf(),
                Arc::new(NoopEventSink),
                process_control.clone(),
            );

            let error = runtime
                .disconnect_for_replacement("com.attson.http")
                .await
                .unwrap_err();

            assert_eq!(error.code, "NATIVE_SERVICE_OWNER_UNVERIFIED");
            assert_eq!(process_control.stops.load(Ordering::SeqCst), 0);
        }
    }

    #[tokio::test]
    async fn replacement_rejects_a_tampered_signed_service_without_stopping() {
        let directory = tempdir().unwrap();
        let store_root = directory.path().join("plugins");
        let store = native_service_store(&store_root, b"tampered", b"signed-service");
        let process_control = Arc::new(ExternalTestProcessControl {
            executable: store_root.join("apps/com.attson.http/0.1.0-alpha.0/native/service"),
            running: AtomicBool::new(true),
            stops: AtomicUsize::new(0),
        });
        let runtime = NativeServiceRuntime::with_process_control(
            store,
            directory.path().to_path_buf(),
            Arc::new(NoopEventSink),
            process_control.clone(),
        );

        let error = runtime
            .disconnect_for_replacement("com.attson.http")
            .await
            .unwrap_err();

        assert_eq!(error.code, "NATIVE_SERVICE_BINARY_HASH_MISMATCH");
        assert_eq!(process_control.stops.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn replacement_reports_a_timeout_when_the_previous_service_does_not_exit() {
        let process_control = ExternalTestProcessControl {
            executable: PathBuf::new(),
            running: AtomicBool::new(true),
            stops: AtomicUsize::new(0),
        };

        let error = wait_for_external_process_exit(&process_control, 4242, Duration::ZERO)
            .await
            .unwrap_err();

        assert_eq!(error.code, "NATIVE_SERVICE_STOP_TIMEOUT");
    }

    #[tokio::test]
    async fn failed_explicit_disconnect_keeps_background_recovery_suppressed() {
        let directory = tempdir().unwrap();
        let store_root = directory.path().join("plugins");
        let store = native_service_store(&store_root, b"signed-service", b"signed-service");
        set_background_lifecycle(&store_root, "com.attson.http");
        let data_directory = directory.path().join("http");
        std::fs::create_dir_all(&data_directory).unwrap();
        let endpoint_path = data_directory.join("service.endpoint.json");
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        write_test_endpoint(&endpoint_path, listener.local_addr().unwrap().port());
        let server = tokio::spawn(fake_service(
            listener,
            data_directory.to_string_lossy().to_string(),
        ));
        let client = ServiceClient::connect(
            &endpoint_path,
            &data_directory,
            "com.attson.http",
            "attool-test",
        )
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
                    attempts: Arc::clone(&attempts),
                })),
            },
        );

        let error = runtime.disconnect("com.attson.http").await.unwrap_err();

        assert_eq!(error.code, "NATIVE_SERVICE_STOP_FAILED");
        assert!(!runtime.accepts_live_connection("com.attson.http", "0.1.0-alpha.0", 1));
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        assert!(!runtime.recovery_allowed("com.attson.http"));
        assert!(runtime
            .clients
            .lock()
            .unwrap()
            .get("com.attson.http")
            .is_some_and(|connected| connected.process.is_some()));
        server.abort();
    }

    #[tokio::test]
    async fn failed_disconnect_cleanup_retains_the_owned_process_for_recovery() {
        let directory = tempdir().unwrap();
        let store_root = directory.path().join("plugins");
        let store = native_service_store(&store_root, b"signed-service", b"signed-service");
        set_background_lifecycle(&store_root, "com.attson.http");
        let data_directory = directory.path().join("http");
        std::fs::create_dir_all(&data_directory).unwrap();
        let endpoint_path = data_directory.join("service.endpoint.json");
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        write_test_endpoint(&endpoint_path, listener.local_addr().unwrap().port());
        let server = tokio::spawn(fake_service(
            listener,
            data_directory.to_string_lossy().to_string(),
        ));
        let client = ServiceClient::connect(
            &endpoint_path,
            &data_directory,
            "com.attson.http",
            "attool-test",
        )
        .await
        .unwrap();
        client.state.lock().unwrap().disconnected = Some(disconnected());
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
                    attempts: Arc::clone(&attempts),
                })),
            },
        );
        runtime.set_recovery_suppressed("com.attson.http", true);

        runtime
            .handle_connection_closed("com.attson.http", 1, disconnected())
            .await;

        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        assert!(runtime
            .clients
            .lock()
            .unwrap()
            .get("com.attson.http")
            .is_some_and(|connected| connected.process.is_some()));
        server.abort();
    }

    #[tokio::test]
    async fn unexpected_disconnect_cleanup_is_serialized_with_connection_replacement() {
        let directory = tempdir().unwrap();
        let store = native_service_store(
            &directory.path().join("plugins"),
            b"signed-service",
            b"signed-service",
        );
        let endpoint = directory.path().join("service.endpoint.json");
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        write_test_endpoint(&endpoint, listener.local_addr().unwrap().port());
        let server = tokio::spawn(fake_service(
            listener,
            directory.path().to_string_lossy().into_owned(),
        ));
        let client = ServiceClient::connect(
            &endpoint,
            directory.path(),
            "com.attson.http",
            "attool-test",
        )
        .await
        .unwrap();
        let runtime = NativeServiceRuntime::with_event_sink(
            store,
            directory.path().to_path_buf(),
            Arc::new(NoopEventSink),
        );
        runtime.set_recovery_suppressed("com.attson.http", true);
        runtime.clients.lock().unwrap().insert(
            "com.attson.http".into(),
            ConnectedService {
                version: "0.1.0-alpha.0".into(),
                generation: 1,
                client,
                process: None,
            },
        );
        let connection_lock = Arc::new(tokio::sync::Mutex::new(()));
        runtime
            .connect_locks
            .lock()
            .unwrap()
            .insert("com.attson.http".into(), connection_lock.clone());
        let guard = connection_lock.lock().await;
        let cleanup = async {
            runtime
                .handle_connection_closed("com.attson.http", 1, disconnected())
                .await;
        };
        tokio::pin!(cleanup);
        assert!(
            tokio::time::timeout(Duration::from_millis(20), &mut cleanup)
                .await
                .is_err()
        );
        assert!(runtime
            .clients
            .lock()
            .unwrap()
            .contains_key("com.attson.http"));
        assert!(runtime.generation_is_current("com.attson.http", 1));
        drop(guard);
        cleanup.await;
        assert!(!runtime
            .clients
            .lock()
            .unwrap()
            .contains_key("com.attson.http"));
        assert!(!runtime.generation_is_current("com.attson.http", 1));
        server.abort();
    }

    #[tokio::test]
    async fn an_enabled_background_service_reconnects_after_its_connection_closes() {
        let directory = tempdir().unwrap();
        let store_root = directory.path().join("plugins");
        let store = native_service_store(&store_root, b"signed-service", b"signed-service");
        set_background_lifecycle(&store_root, "com.attson.http");
        let data_directory = directory.path().join("http");
        std::fs::create_dir_all(&data_directory).unwrap();
        let endpoint_path = data_directory.join("service.endpoint.json");
        let first_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        write_test_endpoint(&endpoint_path, first_listener.local_addr().unwrap().port());
        let (stop_first_tx, stop_first_rx) = oneshot::channel();
        let first_server = tokio::spawn(fake_persistent_service(
            first_listener,
            data_directory.to_string_lossy().to_string(),
            "com.attson.http",
            1,
            stop_first_rx,
        ));
        let states = Arc::new(Mutex::new(Vec::new()));
        let runtime = NativeServiceRuntime::with_event_sink(
            store,
            directory.path().to_path_buf(),
            Arc::new(RecordingStatusSink {
                states: Arc::clone(&states),
            }),
        );
        runtime.connect("com.attson.http").await.unwrap();
        assert_eq!(
            runtime
                .request("com.attson.http", "data.tabs.list", json!({}))
                .await
                .unwrap(),
            json!({ "generation": 1 })
        );

        let second_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        write_test_endpoint(&endpoint_path, second_listener.local_addr().unwrap().port());
        let (stop_second_tx, stop_second_rx) = oneshot::channel();
        let second_server = tokio::spawn(fake_persistent_service(
            second_listener,
            data_directory.to_string_lossy().to_string(),
            "com.attson.http",
            2,
            stop_second_rx,
        ));
        stop_first_tx.send(()).unwrap();
        first_server.await.unwrap();

        let recovered = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Ok(result) = runtime
                    .request("com.attson.http", "data.tabs.list", json!({}))
                    .await
                {
                    if result == json!({ "generation": 2 }) {
                        break result;
                    }
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("background service should reconnect without an explicit connect call");

        assert_eq!(recovered, json!({ "generation": 2 }));
        assert!(states
            .lock()
            .unwrap()
            .iter()
            .any(|state| state == "recovering"));
        runtime
            .handle_connection_closed("com.attson.http", 1, disconnected())
            .await;
        assert_eq!(
            runtime
                .request("com.attson.http", "data.tabs.list", json!({}))
                .await
                .unwrap(),
            json!({ "generation": 2 })
        );
        runtime.disconnect("com.attson.http").await.unwrap();
        let _ = stop_second_tx.send(());
        second_server.await.unwrap();
    }

    #[tokio::test]
    async fn an_initial_background_connection_failure_keeps_retrying() {
        let directory = tempdir().unwrap();
        let store_root = directory.path().join("plugins");
        let store = native_service_store(&store_root, b"signed-service", b"signed-service");
        set_background_lifecycle(&store_root, "com.attson.http");
        let data_directory = directory.path().join("http");
        let endpoint_path = data_directory.join("service.endpoint.json");
        let runtime = NativeServiceRuntime::with_event_sink(
            store,
            directory.path().to_path_buf(),
            Arc::new(NoopEventSink),
        );

        let error = runtime.connect("com.attson.http").await.unwrap_err();
        assert_eq!(error.code, "NATIVE_SERVICE_START_FAILED");

        std::fs::create_dir_all(&data_directory).unwrap();
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        write_test_endpoint(&endpoint_path, listener.local_addr().unwrap().port());
        let (stop_tx, stop_rx) = oneshot::channel();
        let server = tokio::spawn(fake_persistent_service(
            listener,
            data_directory.to_string_lossy().to_string(),
            "com.attson.http",
            3,
            stop_rx,
        ));

        let recovered = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Ok(result) = runtime
                    .request("com.attson.http", "data.tabs.list", json!({}))
                    .await
                {
                    break result;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("initial background failure should keep retrying");

        assert_eq!(recovered, json!({ "generation": 3 }));
        runtime.disconnect("com.attson.http").await.unwrap();
        let _ = stop_tx.send(());
        server.await.unwrap();
    }

    #[tokio::test]
    async fn explicit_disconnect_suppresses_background_recovery() {
        let directory = tempdir().unwrap();
        let store_root = directory.path().join("plugins");
        let store = native_service_store(&store_root, b"signed-service", b"signed-service");
        set_background_lifecycle(&store_root, "com.attson.http");
        let data_directory = directory.path().join("http");
        std::fs::create_dir_all(&data_directory).unwrap();
        let endpoint_path = data_directory.join("service.endpoint.json");
        let first_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        write_test_endpoint(&endpoint_path, first_listener.local_addr().unwrap().port());
        let (stop_first_tx, stop_first_rx) = oneshot::channel();
        let first_server = tokio::spawn(fake_persistent_service(
            first_listener,
            data_directory.to_string_lossy().to_string(),
            "com.attson.http",
            1,
            stop_first_rx,
        ));
        let runtime = NativeServiceRuntime::with_event_sink(
            store,
            directory.path().to_path_buf(),
            Arc::new(NoopEventSink),
        );
        runtime.connect("com.attson.http").await.unwrap();

        runtime.disconnect("com.attson.http").await.unwrap();
        let _ = stop_first_tx.send(());
        first_server.await.unwrap();
        let second_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        write_test_endpoint(&endpoint_path, second_listener.local_addr().unwrap().port());
        let accepted = tokio::time::timeout(Duration::from_millis(600), second_listener.accept())
            .await
            .is_ok();

        assert!(
            !accepted,
            "explicit disconnect must cancel background recovery"
        );
        assert!(!runtime.is_connected("com.attson.http"));
        assert_eq!(
            runtime.status_for("com.attson.http").unwrap().state,
            "disconnected"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "requires ATHTTP_TEST_PACKAGE"]
    async fn packaged_plugin_installs_launches_and_shares_data_with_a_second_client() {
        let package =
            std::env::var("ATHTTP_TEST_PACKAGE").expect("ATHTTP_TEST_PACKAGE is required");
        let directory = tempdir().unwrap();
        let store = PluginStore::open(directory.path().join("plugins")).unwrap();
        let public_key = VerifyingKey::from_bytes(&[
            0xd7, 0x5a, 0x98, 0x01, 0x82, 0xb1, 0x0a, 0xb7, 0xd5, 0x4b, 0xfe, 0xd3, 0xc9, 0x64,
            0x07, 0x3a, 0x0e, 0xe1, 0x72, 0xf3, 0xda, 0xa6, 0x23, 0x25, 0xaf, 0x02, 0x1a, 0x68,
            0xf7, 0x07, 0x51, 0x1a,
        ])
        .unwrap();
        let keys = HashMap::from([("attool-p0-test".to_string(), public_key)]);
        let installed = store
            .install(
                Path::new(&package),
                &HostEnvironment::current("2.0.0"),
                &keys,
            )
            .unwrap();
        assert_eq!(installed.app_id, "com.attson.http");
        assert!(installed.native_service.is_some());

        let data_directory = directory.path().join("http");
        let runtime = NativeServiceRuntime::with_event_sink(
            store,
            directory.path().to_path_buf(),
            Arc::new(NoopEventSink),
        );
        runtime.connect("com.attson.http").await.unwrap();
        runtime
            .request(
                "com.attson.http",
                "data.tabs.upsert",
                json!({
                    "row": {
                        "id": "shared-tab",
                        "title": "Shared request",
                        "orderIndex": 0,
                        "isActive": true,
                        "specJson": "{}",
                        "updatedAt": 1_797_000_000_000_i64,
                        "kind": "http"
                    }
                }),
            )
            .await
            .unwrap();

        let second_client = ServiceClient::connect(
            &data_directory.join("service.endpoint.json"),
            &data_directory,
            "com.attson.http",
            "standalone-test",
        )
        .await
        .unwrap();
        let tabs = second_client
            .request("data.tabs.list", json!({}))
            .await
            .unwrap();
        assert_eq!(tabs[0]["id"], "shared-tab");

        let upstream = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let upstream_address = upstream.local_addr().unwrap();
        let upstream_task = tokio::spawn(async move {
            let (mut stream, _) = upstream.accept().await.unwrap();
            let mut request = Vec::new();
            BufReader::new(&mut stream)
                .read_until(b'\n', &mut request)
                .await
                .unwrap();
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi")
                .await
                .unwrap();
        });
        let response = runtime
            .request(
                "com.attson.http",
                "http.send",
                json!({
                    "request": {
                        "method": "GET",
                        "url": format!("http://{upstream_address}/hello"),
                        "timeoutSeconds": 5
                    },
                    "cancelTokenId": "package-smoke"
                }),
            )
            .await
            .unwrap();
        assert_eq!(response["status"], 200);
        assert_eq!(response["body"], "hi");
        upstream_task.await.unwrap();

        stop_packaged_service(&data_directory);
    }

    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "requires ATARIA2_TEST_PACKAGE"]
    async fn packaged_aria2_plugin_installs_downloads_and_shares_history() {
        let package =
            std::env::var("ATARIA2_TEST_PACKAGE").expect("ATARIA2_TEST_PACKAGE is required");
        let directory = tempdir().unwrap();
        let store = PluginStore::open(directory.path().join("plugins")).unwrap();
        let public_key = VerifyingKey::from_bytes(&[
            0xd7, 0x5a, 0x98, 0x01, 0x82, 0xb1, 0x0a, 0xb7, 0xd5, 0x4b, 0xfe, 0xd3, 0xc9, 0x64,
            0x07, 0x3a, 0x0e, 0xe1, 0x72, 0xf3, 0xda, 0xa6, 0x23, 0x25, 0xaf, 0x02, 0x1a, 0x68,
            0xf7, 0x07, 0x51, 0x1a,
        ])
        .unwrap();
        let keys = HashMap::from([("attool-p0-test".to_string(), public_key)]);
        let installed = store
            .install(
                Path::new(&package),
                &HostEnvironment::current("2.0.0"),
                &keys,
            )
            .unwrap();
        assert_eq!(installed.app_id, "com.attson.aria2");

        let runtime = NativeServiceRuntime::with_event_sink(
            store,
            directory.path().to_path_buf(),
            Arc::new(NoopEventSink),
        );
        runtime.connect("com.attson.aria2").await.unwrap();
        let upstream = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let upstream_address = upstream.local_addr().unwrap();
        let upstream_task = tokio::spawn(async move {
            let (mut stream, _) = upstream.accept().await.unwrap();
            let mut request = Vec::new();
            BufReader::new(&mut stream)
                .read_until(b'\n', &mut request)
                .await
                .unwrap();
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 13\r\n\r\nataria2-smoke")
                .await
                .unwrap();
        });
        let output = directory.path().join("downloads");
        std::fs::create_dir_all(&output).unwrap();
        let started = runtime
            .request(
                "com.attson.aria2",
                "download.tasks.start",
                json!({ "request": {
                    "url": format!("http://{upstream_address}/payload.bin"),
                    "downloadDir": output,
                    "fileName": "payload.bin"
                }}),
            )
            .await
            .unwrap();
        let id = started["id"].as_str().unwrap().to_string();
        upstream_task.await.unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let listed = runtime
                    .request("com.attson.aria2", "download.tasks.list", json!({}))
                    .await
                    .unwrap();
                if listed["tasks"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|task| task["id"] == id && task["status"] == "completed")
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            std::fs::read(output.join("payload.bin")).unwrap(),
            b"ataria2-smoke"
        );

        let data_directory = directory.path().join("aria2");
        let second_client = ServiceClient::connect(
            &data_directory.join("service.endpoint.json"),
            &data_directory,
            "com.attson.aria2",
            "standalone-test",
        )
        .await
        .unwrap();
        let listed = second_client
            .request("download.tasks.list", json!({}))
            .await
            .unwrap();
        assert_eq!(listed["tasks"][0]["id"], id);
    }

    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "requires ATCLIPBOARD_TEST_PACKAGE"]
    async fn packaged_clipboard_plugin_preserves_owned_data_across_lifecycle_changes() {
        let package = std::env::var("ATCLIPBOARD_TEST_PACKAGE")
            .expect("ATCLIPBOARD_TEST_PACKAGE is required");
        let directory = tempdir().unwrap();
        let store = PluginStore::open(directory.path().join("plugins")).unwrap();
        let public_key = VerifyingKey::from_bytes(&[
            0xd7, 0x5a, 0x98, 0x01, 0x82, 0xb1, 0x0a, 0xb7, 0xd5, 0x4b, 0xfe, 0xd3, 0xc9, 0x64,
            0x07, 0x3a, 0x0e, 0xe1, 0x72, 0xf3, 0xda, 0xa6, 0x23, 0x25, 0xaf, 0x02, 0x1a, 0x68,
            0xf7, 0x07, 0x51, 0x1a,
        ])
        .unwrap();
        let keys = HashMap::from([("attool-p0-test".to_string(), public_key)]);
        let environment = HostEnvironment::current("2.0.0");
        let installed = store
            .install(Path::new(&package), &environment, &keys)
            .unwrap();
        assert_eq!(installed.app_id, "com.attson.clipboard");
        assert_eq!(installed.publisher_key_id, "attool-p0-test");
        assert_eq!(
            installed.native_service.as_ref().unwrap().lifecycle,
            "background"
        );
        assert_eq!(
            installed.windows.get("history").unwrap().presentation,
            "bottomPanel"
        );
        assert_eq!(
            installed.windows.get("preview").unwrap().presentation,
            "centeredDialog"
        );
        for entry in [None, Some("ui/history.html"), Some("ui/preview.html")] {
            let asset = store.read_entry("com.attson.clipboard", entry).unwrap();
            assert_eq!(asset.content_type, "text/html; charset=utf-8");
            assert!(String::from_utf8(asset.bytes).unwrap().contains("<html"));
        }

        let data_directory = directory.path().join("clipboard");
        let runtime = NativeServiceRuntime::with_event_sink(
            store,
            directory.path().to_path_buf(),
            Arc::new(NoopEventSink),
        );
        runtime.connect("com.attson.clipboard").await.unwrap();
        let settings = runtime
            .request("com.attson.clipboard", "clipboard.settings.get", json!({}))
            .await
            .unwrap();
        assert_eq!(settings["retentionLimit"], 500);
        let history = runtime
            .request(
                "com.attson.clipboard",
                "clipboard.history.list",
                json!({ "limit": 20 }),
            )
            .await
            .unwrap();
        assert_eq!(history["items"], json!([]));
        runtime
            .request(
                "com.attson.clipboard",
                "clipboard.settings.update",
                json!({ "settings": {
                    "captureEnabled": false,
                    "retentionLimit": 321,
                    "shortcut": settings["shortcut"].as_str().unwrap()
                }}),
            )
            .await
            .unwrap();

        let marker_path = data_directory.join("clipboard-takeover.json");
        let marker: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&marker_path).unwrap()).unwrap();
        assert_eq!(marker["state"], "owned");
        let marker_bytes = std::fs::read(&marker_path).unwrap();
        assert!(data_directory.join("clipboard_history.sqlite3").is_file());

        runtime.disconnect("com.attson.clipboard").await.unwrap();
        runtime
            .store
            .lock()
            .unwrap()
            .set_enabled("com.attson.clipboard", false)
            .unwrap();
        assert!(!runtime.is_connected("com.attson.clipboard"));
        let disabled = runtime
            .request("com.attson.clipboard", "clipboard.settings.get", json!({}))
            .await
            .unwrap_err();
        assert_eq!(disabled.code, "NATIVE_SERVICE_PLUGIN_DISABLED");

        runtime
            .store
            .lock()
            .unwrap()
            .set_enabled("com.attson.clipboard", true)
            .unwrap();
        runtime.connect("com.attson.clipboard").await.unwrap();
        let settings = runtime
            .request("com.attson.clipboard", "clipboard.settings.get", json!({}))
            .await
            .unwrap();
        assert_eq!(settings["retentionLimit"], 321);

        runtime.disconnect("com.attson.clipboard").await.unwrap();
        runtime
            .store
            .lock()
            .unwrap()
            .uninstall("com.attson.clipboard", false)
            .unwrap();
        assert_eq!(std::fs::read(&marker_path).unwrap(), marker_bytes);
        assert!(data_directory.join("clipboard_history.sqlite3").is_file());

        runtime
            .store
            .lock()
            .unwrap()
            .install(Path::new(&package), &environment, &keys)
            .unwrap();
        runtime.connect("com.attson.clipboard").await.unwrap();
        let settings = runtime
            .request("com.attson.clipboard", "clipboard.settings.get", json!({}))
            .await
            .unwrap();
        assert_eq!(settings["retentionLimit"], 321);
        assert_eq!(std::fs::read(&marker_path).unwrap(), marker_bytes);

        stop_packaged_service(&data_directory);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "requires ATCLIPBOARD_REAL_FLOW_ROOT and ATCLIPBOARD_TEST_PACKAGE"]
    async fn packaged_clipboard_plugin_captures_and_restores_the_real_wayland_clipboard() {
        let app_data_root = std::path::PathBuf::from(
            std::env::var("ATCLIPBOARD_REAL_FLOW_ROOT")
                .expect("ATCLIPBOARD_REAL_FLOW_ROOT is required"),
        );
        assert!(
            app_data_root.join("clipboard-real-flow-approved").is_file(),
            "real clipboard flow is restricted to an explicitly approved root"
        );
        let _clipboard_snapshot = WaylandClipboardSnapshot::capture();
        let package = std::env::var("ATCLIPBOARD_TEST_PACKAGE")
            .expect("ATCLIPBOARD_TEST_PACKAGE is required");
        let store = PluginStore::open(app_data_root.join("plugins")).unwrap();
        let public_key = VerifyingKey::from_bytes(&[
            0xd7, 0x5a, 0x98, 0x01, 0x82, 0xb1, 0x0a, 0xb7, 0xd5, 0x4b, 0xfe, 0xd3, 0xc9, 0x64,
            0x07, 0x3a, 0x0e, 0xe1, 0x72, 0xf3, 0xda, 0xa6, 0x23, 0x25, 0xaf, 0x02, 0x1a, 0x68,
            0xf7, 0x07, 0x51, 0x1a,
        ])
        .unwrap();
        let keys = HashMap::from([("attool-p0-test".to_string(), public_key)]);
        if !store
            .list()
            .unwrap()
            .iter()
            .any(|plugin| plugin.app_id == "com.attson.clipboard")
        {
            store
                .install(
                    Path::new(&package),
                    &HostEnvironment::current("2.0.0"),
                    &keys,
                )
                .unwrap();
        }
        let runtime = NativeServiceRuntime::with_event_sink(
            store,
            app_data_root.clone(),
            Arc::new(NoopEventSink),
        );
        runtime.connect("com.attson.clipboard").await.unwrap();
        let mut service_cleanup = PackagedServiceCleanup::new(app_data_root.join("clipboard"));
        cleanup_clipboard_query(&runtime, "atclipboard-real-").await;
        let recovery_settings = runtime
            .request("com.attson.clipboard", "clipboard.settings.get", json!({}))
            .await
            .unwrap();
        runtime
            .request(
                "com.attson.clipboard",
                "clipboard.settings.update",
                json!({ "settings": {
                    "captureEnabled": true,
                    "retentionLimit": 500,
                    "shortcut": recovery_settings["shortcut"]
                }}),
            )
            .await
            .unwrap();
        let original_ids = clipboard_all_ids(&runtime).await;
        assert_eq!(original_ids.len(), 500);
        let original_settings = runtime
            .request("com.attson.clipboard", "clipboard.settings.get", json!({}))
            .await
            .unwrap();
        assert_eq!(original_settings["captureEnabled"], true);
        assert_eq!(original_settings["retentionLimit"], 500);
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            assert!(original_settings["unavailableReason"].is_string());
            assert_eq!(
                original_settings["systemShortcutCommand"],
                "atclipboard --history"
            );
        }
        runtime
            .request(
                "com.attson.clipboard",
                "clipboard.settings.update",
                json!({ "settings": {
                    "captureEnabled": true,
                    "retentionLimit": 1000,
                    "shortcut": original_settings["shortcut"]
                }}),
            )
            .await
            .unwrap();

        let flow = tempdir().unwrap();
        let marker = uuid::Uuid::new_v4().to_string();
        let mut test_ids = Vec::new();

        let text = format!("atclipboard-real-text-{marker}");
        wayland_copy("text/plain;charset=utf-8", text.as_bytes());
        let text_item = wait_for_clipboard_query(&runtime, &text).await;
        let text_id = text_item["id"].as_str().unwrap().to_string();
        test_ids.push(text_id.clone());
        runtime
            .request(
                "com.attson.clipboard",
                "clipboard.history.restore",
                json!({ "id": text_id }),
            )
            .await
            .unwrap();
        assert_eq!(wayland_paste(None), text.as_bytes());

        let long_prefix = format!("atclipboard-real-long-{marker}-");
        let long_text = format!("{long_prefix}{}", "x".repeat(300_000));
        wayland_copy("text/plain;charset=utf-8", long_text.as_bytes());
        let long_item = wait_for_clipboard_query(&runtime, &long_prefix).await;
        assert_eq!(long_item["contentTruncated"], true);
        let long_id = long_item["id"].as_str().unwrap().to_string();
        test_ids.push(long_id.clone());
        let long_preview = runtime
            .request(
                "com.attson.clipboard",
                "clipboard.history.get",
                json!({ "id": long_id }),
            )
            .await
            .unwrap();
        assert_eq!(long_preview["contentTruncated"], true);
        assert!(long_preview["contentText"].as_str().unwrap().len() <= 256 * 1024);
        runtime
            .request(
                "com.attson.clipboard",
                "clipboard.history.restore",
                json!({ "id": long_id }),
            )
            .await
            .unwrap();
        assert_eq!(wayland_paste(None), long_text.as_bytes());

        let file_path = flow
            .path()
            .join(format!("atclipboard-real-file-{marker}.txt"));
        std::fs::write(&file_path, b"atclipboard real flow").unwrap();
        let file_uri = format!("file://{}\r\n", file_path.to_string_lossy());
        wayland_copy("text/uri-list", file_uri.as_bytes());
        let file_item =
            wait_for_clipboard_query(&runtime, &format!("atclipboard-real-file-{marker}.txt"))
                .await;
        assert_eq!(file_item["kind"], "files");
        let file_id = file_item["id"].as_str().unwrap().to_string();
        test_ids.push(file_id.clone());
        let file_preview = runtime
            .request(
                "com.attson.clipboard",
                "clipboard.history.get",
                json!({ "id": file_id }),
            )
            .await
            .unwrap();
        assert_eq!(
            file_preview["filePaths"][0],
            file_path.to_string_lossy().as_ref()
        );
        runtime
            .request(
                "com.attson.clipboard",
                "clipboard.history.restore",
                json!({ "id": file_id }),
            )
            .await
            .unwrap();
        assert_eq!(wayland_paste(None), file_path.to_string_lossy().as_bytes());

        let known_images = clipboard_kind_ids(&runtime, "image").await;
        let image_path = flow.path().join("large.png");
        let image = RgbaImage::from_fn(1200, 900, |x, y| {
            Rgba([
                ((x * 31 + y * 17) % 251) as u8,
                ((x * 13 + y * 47) % 253) as u8,
                ((x * 7 + y * 19) % 255) as u8,
                255,
            ])
        });
        image.save(&image_path).unwrap();
        wayland_copy("image/png", &std::fs::read(&image_path).unwrap());
        let image_item = wait_for_new_clipboard_kind(&runtime, "image", &known_images).await;
        assert!(image_item["previewDataUrl"].as_str().unwrap().len() <= 2 * 1024 * 1024);
        let image_id = image_item["id"].as_str().unwrap().to_string();
        test_ids.push(image_id.clone());
        let image_preview = runtime
            .request(
                "com.attson.clipboard",
                "clipboard.history.get",
                json!({ "id": image_id }),
            )
            .await
            .unwrap();
        assert!(image_preview["previewDataUrl"].as_str().unwrap().len() <= 2 * 1024 * 1024);
        runtime
            .request(
                "com.attson.clipboard",
                "clipboard.history.restore",
                json!({ "id": image_id }),
            )
            .await
            .unwrap();
        let restored_image = image::load_from_memory(&wayland_paste(Some("image/png"))).unwrap();
        assert_eq!(restored_image.width(), 1200);
        assert_eq!(restored_image.height(), 900);

        runtime
            .request(
                "com.attson.clipboard",
                "clipboard.settings.update",
                json!({ "settings": {
                    "captureEnabled": false,
                    "retentionLimit": 1000,
                    "shortcut": original_settings["shortcut"]
                }}),
            )
            .await
            .unwrap();
        let paused_text = format!("atclipboard-real-paused-{marker}");
        wayland_copy("text/plain;charset=utf-8", paused_text.as_bytes());
        tokio::time::sleep(Duration::from_millis(1_200)).await;
        assert!(clipboard_query_items(&runtime, &paused_text)
            .await
            .is_empty());
        runtime
            .request(
                "com.attson.clipboard",
                "clipboard.settings.update",
                json!({ "settings": {
                    "captureEnabled": true,
                    "retentionLimit": 1000,
                    "shortcut": original_settings["shortcut"]
                }}),
            )
            .await
            .unwrap();
        let resumed_item = wait_for_clipboard_query(&runtime, &paused_text).await;
        test_ids.push(resumed_item["id"].as_str().unwrap().to_string());

        for id in test_ids {
            runtime
                .request(
                    "com.attson.clipboard",
                    "clipboard.history.delete",
                    json!({ "id": id }),
                )
                .await
                .unwrap();
        }
        runtime
            .request(
                "com.attson.clipboard",
                "clipboard.settings.update",
                json!({ "settings": {
                    "captureEnabled": true,
                    "retentionLimit": 500,
                    "shortcut": original_settings["shortcut"]
                }}),
            )
            .await
            .unwrap();
        assert_eq!(clipboard_all_ids(&runtime).await, original_ids);
        runtime.disconnect("com.attson.clipboard").await.unwrap();
        service_cleanup.stop();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(
                &std::fs::read(app_data_root.join("clipboard/clipboard-takeover.json")).unwrap()
            )
            .unwrap()["state"],
            "owned"
        );
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "requires ATCLIPBOARD_DESTRUCTIVE_FLOW_ROOT and ATCLIPBOARD_TEST_PACKAGE"]
    async fn packaged_clipboard_plugin_applies_retention_and_clears_only_unpinned_history() {
        let app_data_root = PathBuf::from(
            std::env::var("ATCLIPBOARD_DESTRUCTIVE_FLOW_ROOT")
                .expect("ATCLIPBOARD_DESTRUCTIVE_FLOW_ROOT is required"),
        );
        assert!(
            app_data_root
                .join("clipboard-destructive-flow-approved")
                .is_file(),
            "destructive clipboard flow is restricted to an explicitly approved disposable root"
        );
        let package = std::env::var("ATCLIPBOARD_TEST_PACKAGE")
            .expect("ATCLIPBOARD_TEST_PACKAGE is required");
        let store = PluginStore::open(app_data_root.join("plugins")).unwrap();
        let public_key = VerifyingKey::from_bytes(&[
            0xd7, 0x5a, 0x98, 0x01, 0x82, 0xb1, 0x0a, 0xb7, 0xd5, 0x4b, 0xfe, 0xd3, 0xc9, 0x64,
            0x07, 0x3a, 0x0e, 0xe1, 0x72, 0xf3, 0xda, 0xa6, 0x23, 0x25, 0xaf, 0x02, 0x1a, 0x68,
            0xf7, 0x07, 0x51, 0x1a,
        ])
        .unwrap();
        let keys = HashMap::from([("attool-p0-test".to_string(), public_key)]);
        store
            .install(
                Path::new(&package),
                &HostEnvironment::current("2.0.0"),
                &keys,
            )
            .unwrap();
        let runtime = NativeServiceRuntime::with_event_sink(
            store,
            app_data_root.clone(),
            Arc::new(NoopEventSink),
        );
        runtime.connect("com.attson.clipboard").await.unwrap();
        let mut service_cleanup = PackagedServiceCleanup::new(app_data_root.join("clipboard"));
        let original_settings = runtime
            .request("com.attson.clipboard", "clipboard.settings.get", json!({}))
            .await
            .unwrap();
        assert_eq!(clipboard_all_ids(&runtime).await.len(), 500);
        let initial_image_count = clipboard_kind_ids(&runtime, "image").await.len();
        let initial_asset_count = std::fs::read_dir(app_data_root.join("clipboard/assets"))
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.path().is_file())
            .count();
        let unreferenced_asset_count = initial_asset_count
            .checked_sub(initial_image_count)
            .expect("every image item must have one owned asset");
        let first_page = runtime
            .request(
                "com.attson.clipboard",
                "clipboard.history.list",
                json!({ "limit": 100 }),
            )
            .await
            .unwrap();
        let pinned = first_page["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["isPinned"] == true)
            .unwrap();
        let pinned_id = pinned["id"].as_str().unwrap().to_string();
        let pinned_is_image = pinned["kind"] == "image";

        runtime
            .request(
                "com.attson.clipboard",
                "clipboard.settings.update",
                json!({ "settings": {
                    "captureEnabled": false,
                    "retentionLimit": 50,
                    "shortcut": original_settings["shortcut"]
                }}),
            )
            .await
            .unwrap();
        let retained = clipboard_all_ids(&runtime).await;
        assert_eq!(retained.len(), 50);
        assert!(retained.contains(&pinned_id));

        let cleared = runtime
            .request(
                "com.attson.clipboard",
                "clipboard.history.clearUnpinned",
                json!({}),
            )
            .await
            .unwrap();
        assert_eq!(cleared["deletedCount"], 49);
        assert_eq!(
            clipboard_all_ids(&runtime).await,
            HashSet::from([pinned_id])
        );
        let remaining_assets = std::fs::read_dir(app_data_root.join("clipboard/assets"))
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.path().is_file())
            .count();
        assert_eq!(
            remaining_assets,
            unreferenced_asset_count + usize::from(pinned_is_image)
        );

        runtime.disconnect("com.attson.clipboard").await.unwrap();
        service_cleanup.stop();
    }

    #[cfg(target_os = "linux")]
    struct WaylandClipboardSnapshot {
        value: Option<(String, Vec<u8>)>,
    }

    #[cfg(target_os = "linux")]
    impl WaylandClipboardSnapshot {
        fn capture() -> Self {
            let types = Command::new("wl-paste")
                .arg("--list-types")
                .output()
                .ok()
                .filter(|output| output.status.success())
                .map(|output| {
                    String::from_utf8_lossy(&output.stdout)
                        .lines()
                        .map(str::to_string)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let mime = [
                "image/png",
                "text/uri-list",
                "text/plain;charset=utf-8",
                "text/plain",
            ]
            .into_iter()
            .find(|candidate| types.iter().any(|value| value == candidate))
            .map(str::to_string)
            .or_else(|| types.into_iter().find(|value| !value.is_empty()));
            let value = mime.and_then(|mime| {
                let output = Command::new("wl-paste")
                    .args(["--no-newline", "--type", &mime])
                    .output()
                    .ok()?;
                output.status.success().then_some((mime, output.stdout))
            });
            Self { value }
        }
    }

    #[cfg(target_os = "linux")]
    impl Drop for WaylandClipboardSnapshot {
        fn drop(&mut self) {
            if let Some((mime, bytes)) = self.value.as_ref() {
                let _ = write_wayland_clipboard(mime, bytes);
            } else {
                let _ = Command::new("wl-copy")
                    .arg("--clear")
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
        }
    }

    #[cfg(target_os = "linux")]
    struct PackagedServiceCleanup {
        data_directory: PathBuf,
        armed: bool,
    }

    #[cfg(target_os = "linux")]
    impl PackagedServiceCleanup {
        fn new(data_directory: PathBuf) -> Self {
            Self {
                data_directory,
                armed: true,
            }
        }

        fn stop(&mut self) {
            let lease = std::fs::read_to_string(self.data_directory.join("service.lock")).unwrap();
            let pid = lease.lines().nth(1).unwrap();
            let running = Command::new("kill")
                .args(["-0", pid])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .unwrap()
                .success();
            if running {
                assert!(Command::new("kill")
                    .args(["-TERM", pid])
                    .status()
                    .unwrap()
                    .success());
            }
            self.armed = false;
        }
    }

    #[cfg(target_os = "linux")]
    impl Drop for PackagedServiceCleanup {
        fn drop(&mut self) {
            if !self.armed {
                return;
            }
            let Ok(lease) = std::fs::read_to_string(self.data_directory.join("service.lock"))
            else {
                return;
            };
            let Some(pid) = lease.lines().nth(1) else {
                return;
            };
            let _ = Command::new("kill").args(["-TERM", pid]).status();
        }
    }

    #[cfg(target_os = "linux")]
    fn wayland_copy(mime: &str, bytes: &[u8]) {
        assert!(write_wayland_clipboard(mime, bytes).unwrap());
    }

    #[cfg(target_os = "linux")]
    fn write_wayland_clipboard(mime: &str, bytes: &[u8]) -> io::Result<bool> {
        let mut child = Command::new("wl-copy")
            .args(["--type", mime])
            .stdin(Stdio::piped())
            .spawn()?;
        std::io::Write::write_all(child.stdin.as_mut().unwrap(), bytes)?;
        drop(child.stdin.take());
        Ok(child.wait()?.success())
    }

    #[cfg(target_os = "linux")]
    fn wayland_paste(mime: Option<&str>) -> Vec<u8> {
        let mut command = Command::new("wl-paste");
        command.arg("--no-newline");
        if let Some(mime) = mime {
            command.args(["--type", mime]);
        }
        let output = command.output().unwrap();
        assert!(output.status.success());
        output.stdout
    }

    async fn clipboard_query_items(runtime: &NativeServiceRuntime, query: &str) -> Vec<Value> {
        runtime
            .request(
                "com.attson.clipboard",
                "clipboard.history.list",
                json!({ "query": query, "limit": 20 }),
            )
            .await
            .unwrap()["items"]
            .as_array()
            .unwrap()
            .clone()
    }

    async fn cleanup_clipboard_query(runtime: &NativeServiceRuntime, query: &str) {
        loop {
            let items = clipboard_query_items(runtime, query).await;
            if items.is_empty() {
                return;
            }
            for item in items {
                runtime
                    .request(
                        "com.attson.clipboard",
                        "clipboard.history.delete",
                        json!({ "id": item["id"] }),
                    )
                    .await
                    .unwrap();
            }
        }
    }

    async fn clipboard_all_ids(runtime: &NativeServiceRuntime) -> HashSet<String> {
        let mut ids = HashSet::new();
        let mut cursor: Option<String> = None;
        loop {
            let mut params = json!({ "limit": 100 });
            if let Some(value) = cursor.as_ref() {
                params["cursor"] = Value::String(value.clone());
            }
            let page = runtime
                .request("com.attson.clipboard", "clipboard.history.list", params)
                .await
                .unwrap();
            ids.extend(
                page["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|item| item["id"].as_str().unwrap().to_string()),
            );
            cursor = page["nextCursor"].as_str().map(str::to_string);
            if cursor.is_none() {
                return ids;
            }
        }
    }

    async fn wait_for_clipboard_query(runtime: &NativeServiceRuntime, query: &str) -> Value {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Some(item) = clipboard_query_items(runtime, query)
                    .await
                    .into_iter()
                    .next()
                {
                    return item;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .expect("clipboard item should be captured")
    }

    async fn clipboard_kind_ids(runtime: &NativeServiceRuntime, kind: &str) -> HashSet<String> {
        let mut ids = HashSet::new();
        let mut cursor: Option<String> = None;
        loop {
            let mut params = json!({ "kind": kind, "limit": 100 });
            if let Some(value) = cursor.as_ref() {
                params["cursor"] = Value::String(value.clone());
            }
            let page = runtime
                .request("com.attson.clipboard", "clipboard.history.list", params)
                .await
                .unwrap();
            ids.extend(
                page["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|item| item["id"].as_str().unwrap().to_string()),
            );
            cursor = page["nextCursor"].as_str().map(str::to_string);
            if cursor.is_none() {
                return ids;
            }
        }
    }

    async fn wait_for_new_clipboard_kind(
        runtime: &NativeServiceRuntime,
        kind: &str,
        known: &HashSet<String>,
    ) -> Value {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let listed = runtime
                    .request(
                        "com.attson.clipboard",
                        "clipboard.history.list",
                        json!({ "kind": kind, "limit": 100 }),
                    )
                    .await
                    .unwrap();
                if let Some(item) = listed["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|item| item["id"].as_str().is_some_and(|id| !known.contains(id)))
                {
                    return item.clone();
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .expect("clipboard item kind should be captured")
    }

    #[cfg(unix)]
    fn stop_packaged_service(data_directory: &Path) {
        let lease = std::fs::read_to_string(data_directory.join("service.lock")).unwrap();
        let pid = lease.lines().nth(1).unwrap();
        let status = std::process::Command::new("kill")
            .args(["-TERM", pid])
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    fn image_error_codes_are_an_exact_public_allowlist() {
        let error = super::public_service_error(
            "com.attson.image",
            NativeServiceError::new(
                "IMAGE_PRIVATE_FILENAME",
                "Cannot read /Users/private/input.png",
            ),
        );
        assert_eq!(error.code, "IMAGE_SERVICE_FAILED");
        assert!(!error.message.contains("private"));
    }

    #[test]
    fn capture_permission_error_preserves_code_without_private_details() {
        let error = super::public_service_error(
            "com.attson.image",
            NativeServiceError::new("IMAGE_CAPTURE_PERMISSION_REQUIRED", "Cannot access /Users/private"),
        );
        assert_eq!(error.code, "IMAGE_CAPTURE_PERMISSION_REQUIRED");
        assert_eq!(error.message, "Native service request failed");
    }

    #[tokio::test]
    async fn image_selections_are_private_grants_and_public_batch_tokens_are_restored() {
        for method in ["image.compress", "image.exif.strip"] {
            let directory = tempdir().unwrap();
            let store_root = directory.path().join("plugins");
            let store = native_service_store_for(
                &store_root,
                "com.attson.image",
                &["host.image.process"],
                b"signed-service",
                b"signed-service",
            );
            set_background_lifecycle(&store_root, "com.attson.image");
            let data = directory.path().join("native-services/com.attson.image");
            std::fs::create_dir_all(&data).unwrap();
            let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
            write_test_endpoint(
                &data.join("service.endpoint.json"),
                listener.local_addr().unwrap().port(),
            );
            let (stop, done) = oneshot::channel::<()>();
            let server = tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let (read, mut write) = stream.into_split();
                let mut reader = BufReader::new(read);
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                let hello: Value = serde_json::from_str(&line).unwrap();
                write
                    .write_all(
                        format!(
                            "{}\n",
                            json!({"kind":"handshake","requestId":hello["requestId"]})
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
                for (kind, path, grant) in [
                    ("file", "/selected/input.png", "private-file-grant"),
                    ("directory", "/selected/output", "private-directory-grant"),
                ] {
                    line.clear();
                    reader.read_line(&mut line).await.unwrap();
                    let request: Value = serde_json::from_str(&line).unwrap();
                    assert_eq!(request["kind"], "selection");
                    assert!(request.get("method").is_none());
                    assert_eq!(request["selectionKind"], kind);
                    assert_eq!(request["path"], path);
                    write.write_all(format!("{}\n",json!({"kind":"response","requestId":request["requestId"],"result":grant})).as_bytes()).await.unwrap();
                }
                line.clear();
                reader.read_line(&mut line).await.unwrap();
                let request: Value = serde_json::from_str(&line).unwrap();
                assert_eq!(request["method"], method);
                assert_eq!(
                    request["params"],
                    if method == "image.compress" {
                        json!({"inputTokens":["private-file-grant"],"outputToken":"private-directory-grant","quality":80})
                    } else {
                        json!({"inputToken":"private-file-grant","outputToken":"private-directory-grant"})
                    }
                );
                let result = if method == "image.compress" {
                    json!({"succeeded":[{"inputToken":"private-file-grant","inputName":"input.png","outputName":"input.jpg","originalSize":10,"compressedSize":8}],"failed":[]})
                } else {
                    json!({"outputName":"input-stripped.png"})
                };
                write.write_all(format!("{}\n",json!({"kind":"response","requestId":request["requestId"],"result":result})).as_bytes()).await.unwrap();
                let _ = done.await;
            });
            let runtime = NativeServiceRuntime::with_event_sink(
                store,
                directory.path().to_path_buf(),
                Arc::new(NoopEventSink),
            );
            runtime.connect("com.attson.image").await.unwrap();
            let (_, generation, _) = runtime.image_context("com.attson.image", None).unwrap();
            let scope = crate::plugin::image_selection::SelectionScope {
                frame: "frame-1".into(),
                generation,
            };
            let input = runtime
                .image_selections
                .lock()
                .unwrap()
                .issue(
                    scope.clone(),
                    "file",
                    vec![PathBuf::from("/selected/input.png")],
                )
                .unwrap()
                .remove(0);
            let output = runtime
                .image_selections
                .lock()
                .unwrap()
                .issue(scope, "directory", vec![PathBuf::from("/selected/output")])
                .unwrap()
                .remove(0);
            let params = if method == "image.compress" {
                json!({"inputTokens":[input],"outputToken":output,"quality":80})
            } else {
                json!({"inputToken":input,"outputToken":output})
            };
            assert!(runtime
                .request("com.attson.image", method, params.clone())
                .await
                .is_err());
            assert!(runtime
                .image_request(
                    "com.attson.image",
                    "other-frame",
                    method,
                    params.clone(),
                    || true
                )
                .await
                .is_err());
            let result = runtime
                .image_request(
                    "com.attson.image",
                    "frame-1",
                    method,
                    params.clone(),
                    || true,
                )
                .await
                .unwrap();
            if method == "image.compress" {
                assert_eq!(result["succeeded"][0]["inputToken"], input);
            } else {
                assert_eq!(result, json!({"outputName":"input-stripped.png"}));
            }
            assert!(!result.to_string().contains("private-file-grant"));
            assert!(runtime
                .image_request("com.attson.image", "frame-1", method, params, || true)
                .await
                .is_err());
            let _ = stop.send(());
            server.await.unwrap();
        }
    }

    #[tokio::test]
    async fn confidential_image_grants_cannot_escape_in_results_or_events() {
        for (method, leak_field) in [
            ("image.ocr.run", "text"),
            ("image.exif.read", "value"),
            ("image.compress", "message"),
            ("image.compress", "inputToken"),
        ] {
            let directory = tempdir().unwrap();
            let root = directory.path().join("plugins");
            let store = native_service_store_for(
                &root,
                "com.attson.image",
                &["host.image.process"],
                b"signed-service",
                b"signed-service",
            );
            set_background_lifecycle(&root, "com.attson.image");
            let data = directory.path().join("native-services/com.attson.image");
            std::fs::create_dir_all(&data).unwrap();
            let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
            write_test_endpoint(
                &data.join("service.endpoint.json"),
                listener.local_addr().unwrap().port(),
            );
            let (stop, done) = oneshot::channel::<()>();
            let server = tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let (read, mut write) = stream.into_split();
                let mut reader = BufReader::new(read);
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                let hello: Value = serde_json::from_str(&line).unwrap();
                write
                    .write_all(
                        format!(
                            "{}\n",
                            json!({"kind":"handshake","requestId":hello["requestId"]})
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
                for kind in if method == "image.compress" {
                    vec!["file", "directory"]
                } else {
                    vec!["file"]
                } {
                    line.clear();
                    reader.read_line(&mut line).await.unwrap();
                    let request: Value = serde_json::from_str(&line).unwrap();
                    assert_eq!(request["kind"], "selection");
                    assert_eq!(request["selectionKind"], kind);
                    let grant = if kind == "file" {
                        "private-file-grant"
                    } else {
                        "private-directory-grant"
                    };
                    write.write_all(format!("{}\n", json!({"kind":"response","requestId":request["requestId"],"result":grant})).as_bytes()).await.unwrap();
                }
                for event in [
                    json!({"type":"image.resource.release","resourceId":"private-file-grant"}),
                    json!({"type":"image.recording.error","sessionId":"private-file-grant","code":"IMAGE_RECORDING_FAILED","message":"private-file-grant"}),
                    json!({"type":"image.resource.release","resourceId":"public-resource"}),
                ] {
                    write
                        .write_all(
                            format!("{}\n", json!({"kind":"event","event":event})).as_bytes(),
                        )
                        .await
                        .unwrap();
                }
                line.clear();
                reader.read_line(&mut line).await.unwrap();
                let request: Value = serde_json::from_str(&line).unwrap();
                assert_eq!(request["method"], method);
                let result = match method {
                    "image.ocr.run" => json!({"text":"recognized private-file-grant text"}),
                    "image.exif.read" => json!([{"tag":"Comment","value":"private-file-grant"}]),
                    _ => {
                        if leak_field == "inputToken" {
                            json!({"succeeded":[],"failed":[{"inputToken":"private-directory-grant","inputName":"image.png","message":"failed"}]})
                        } else {
                            json!({"succeeded":[],"failed":[{"inputToken":"private-file-grant","inputName":"image.png","message":"private-directory-grant"}]})
                        }
                    }
                };
                write.write_all(format!("{}\n", json!({"kind":"response","requestId":request["requestId"],"result":result})).as_bytes()).await.unwrap();
                line.clear();
                reader.read_line(&mut line).await.unwrap();
                let request: Value = serde_json::from_str(&line).unwrap();
                write.write_all(format!("{}\n", json!({"kind":"response","requestId":request["requestId"],"result":{"text":"private-file-grant"}})).as_bytes()).await.unwrap();
                let _ = done.await;
            });
            let (sender, mut events) = tokio::sync::mpsc::unbounded_channel();
            let runtime = NativeServiceRuntime::with_event_sink(
                store,
                directory.path().into(),
                Arc::new(RecordingEventSink { sender }),
            );
            runtime.connect("com.attson.image").await.unwrap();
            let (_, generation, _) = runtime.image_context("com.attson.image", None).unwrap();
            let scope = crate::plugin::image_selection::SelectionScope {
                frame: "frame".into(),
                generation,
            };
            let input = runtime
                .image_selections
                .lock()
                .unwrap()
                .issue(
                    scope.clone(),
                    "file",
                    vec![PathBuf::from("/selected/image.png")],
                )
                .unwrap()
                .remove(0);
            let params = if method == "image.compress" {
                let output = runtime
                    .image_selections
                    .lock()
                    .unwrap()
                    .issue(scope, "directory", vec![PathBuf::from("/selected/output")])
                    .unwrap()
                    .remove(0);
                json!({"inputTokens":[input],"outputToken":output,"quality":80})
            } else if method == "image.ocr.run" {
                json!({"inputToken":input,"languages":"eng"})
            } else {
                json!({"inputToken":input})
            };
            let response = runtime
                .image_request("com.attson.image", "frame", method, params, || true)
                .await;
            assert!(
                response.is_err(),
                "private grant leaked from {method}: {response:?}"
            );
            assert_eq!(response.unwrap_err().code, "IMAGE_SERVICE_RESPONSE_INVALID");
            runtime.revoke_image_frame("frame");
            let response = runtime
                .image_request(
                    "com.attson.image",
                    "next-frame",
                    "image.blob.cancel",
                    json!({"sessionId":"blob"}),
                    || true,
                )
                .await;
            assert!(
                response.is_err(),
                "historical private grant leaked: {response:?}"
            );
            let event = tokio::time::timeout(Duration::from_secs(1), events.recv())
                .await
                .unwrap()
                .unwrap()
                .3;
            assert_eq!(
                event,
                json!({"type":"image.resource.release","resourceId":"public-resource"})
            );
            assert!(events.try_recv().is_err());
            let (_, _, client) = runtime.image_context("com.attson.image", None).unwrap();
            assert!(!client.public_image_value(&json!("private-file-grant")));
            let mut disconnected = client.subscribe_disconnect();
            let _ = stop.send(());
            server.await.unwrap();
            tokio::time::timeout(Duration::from_secs(1), async {
                while disconnected.borrow().is_none() {
                    disconnected.changed().await.unwrap();
                }
            })
            .await
            .unwrap();
            let state = client.state.lock().unwrap();
            assert!(state.confidential_grants.is_empty());
            assert!(state.selection_requests.is_empty());
            assert!(state.released_resources.is_empty());
        }
    }

    #[tokio::test]
    async fn image_rpc_completion_is_rejected_after_frame_or_service_invalidation() {
        for revoke_service in [false, true] {
            let directory = tempdir().unwrap();
            let root = directory.path().join("plugins");
            let store = native_service_store_for(
                &root,
                "com.attson.image",
                &["host.image.process"],
                b"signed-service",
                b"signed-service",
            );
            set_background_lifecycle(&root, "com.attson.image");
            let data = directory.path().join("native-services/com.attson.image");
            std::fs::create_dir_all(&data).unwrap();
            let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
            write_test_endpoint(
                &data.join("service.endpoint.json"),
                listener.local_addr().unwrap().port(),
            );
            let (seen, seen_rx) = oneshot::channel();
            let (resume, resume_rx) = oneshot::channel();
            let (stop, done) = oneshot::channel();
            let server = tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let (read, mut write) = stream.into_split();
                let mut reader = BufReader::new(read);
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                let hello: Value = serde_json::from_str(&line).unwrap();
                write
                    .write_all(
                        format!(
                            "{}\n",
                            json!({"kind":"handshake","requestId":hello["requestId"]})
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
                line.clear();
                reader.read_line(&mut line).await.unwrap();
                let request: Value = serde_json::from_str(&line).unwrap();
                let _ = seen.send(());
                let _ = resume_rx.await;
                write.write_all(format!("{}\n",json!({"kind":"response","requestId":request["requestId"],"result":null})).as_bytes()).await.unwrap();
                let _ = done.await;
            });
            let runtime = NativeServiceRuntime::with_event_sink(
                store,
                directory.path().to_path_buf(),
                Arc::new(NoopEventSink),
            );
            runtime.connect("com.attson.image").await.unwrap();
            let valid = Arc::new(AtomicBool::new(true));
            let frame_valid = valid.clone();
            let request_runtime = runtime.clone();
            let request = tokio::spawn(async move {
                request_runtime
                    .image_request(
                        "com.attson.image",
                        "frame",
                        "image.blob.cancel",
                        json!({"sessionId":"blob"}),
                        || frame_valid.load(Ordering::SeqCst),
                    )
                    .await
            });
            seen_rx.await.unwrap();
            if revoke_service {
                let (_, generation, _) = runtime.image_context("com.attson.image", None).unwrap();
                runtime.invalidate_generation("com.attson.image", generation);
            } else {
                valid.store(false, Ordering::SeqCst);
            }
            let _ = resume.send(());
            assert_eq!(
                request.await.unwrap().unwrap_err().code,
                "IMAGE_SERVICE_NOT_CONNECTED"
            );
            let _ = stop.send(());
            server.await.unwrap();
        }
    }

    #[tokio::test]
    async fn image_resources_use_private_envelopes_verified_roots_and_current_generations() {
        let directory = tempdir().unwrap();
        let store_root = directory.path().join("plugins");
        let store = native_service_store_for(
            &store_root,
            "com.attson.image",
            &["host.image.process"],
            b"signed-service",
            b"signed-service",
        );
        let data = directory.path().join("native-services/com.attson.image");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("media"), b"0123456789").unwrap();
        std::fs::write(directory.path().join("secret"), b"0123456789").unwrap();
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        write_test_endpoint(
            &data.join("service.endpoint.json"),
            listener.local_addr().unwrap().port(),
        );
        let (stop, done) = oneshot::channel::<()>();
        let files = data.clone();
        let outside = directory.path().join("secret");
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (read, mut write) = stream.into_split();
            let mut reader = BufReader::new(read);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            let hello: Value = serde_json::from_str(&line).unwrap();
            write
                .write_all(
                    format!(
                        "{}\n",
                        json!({"kind":"handshake","requestId":hello["requestId"]})
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            tokio::pin!(done);
            loop {
                line.clear();
                tokio::select! {_=&mut done=>break,read=reader.read_line(&mut line)=>{if read.unwrap()==0{break;}}}
                let request: Value = serde_json::from_str(&line).unwrap();
                assert_eq!(request["kind"], "resource");
                assert!(request.get("method").is_none());
                assert_eq!(request.as_object().unwrap().len(), 3);
                let id = request["resourceId"].as_str().unwrap();
                if id == "release" {
                    write.write_all(format!("{}\n",json!({"kind":"event","event":{"type":"image.resource.release","resourceId":"resource-1"}})).as_bytes()).await.unwrap();
                }
                let descriptor = json!({"resourceId":id,"path":if id=="outside"{outside.clone()}else{files.join("media")},"mime":if id=="mime"{"text/html"}else{"video/mp4"},"byteLength":if id=="length"{9}else{10},"generation":"service-1","expiresAtMs":u64::MAX});
                write.write_all(format!("{}\n",json!({"kind":"response","requestId":request["requestId"],"result":descriptor})).as_bytes()).await.unwrap();
            }
        });
        let runtime = NativeServiceRuntime::with_event_sink(
            store,
            directory.path().to_path_buf(),
            Arc::new(NoopEventSink),
        );
        runtime.connect("com.attson.image").await.unwrap();
        let (plugin, generation, resource) = runtime
            .resource_descriptor("com.attson.image", "resource-1")
            .await
            .unwrap();
        assert_eq!(plugin.app_id, "com.attson.image");
        assert!((resource.valid)());
        assert!(runtime.resource_connection_is_current(
            &plugin.app_id,
            &plugin.version,
            generation
        ));
        assert!(!runtime.resource_connection_is_current(
            &plugin.app_id,
            &plugin.version,
            generation + 1
        ));
        for id in ["outside", "mime", "length", "/private/file"] {
            let error = runtime
                .resource_descriptor("com.attson.image", id)
                .await
                .err()
                .unwrap();
            assert_eq!(error.code, "HOST_RESOURCE_INVALID");
            assert!(!error.message.contains("/private"));
            assert!(!error
                .message
                .contains(&directory.path().to_string_lossy().to_string()));
        }
        assert!(runtime
            .resource_descriptor("com.attson.http", "resource-1")
            .await
            .is_err());
        runtime
            .resource_descriptor("com.attson.image", "release")
            .await
            .unwrap();
        assert!(
            !(resource.valid)(),
            "service release left an existing descriptor live"
        );
        assert!(runtime
            .resource_descriptor("com.attson.image", "resource-1")
            .await
            .is_err());
        let (_, _, resource) = runtime
            .resource_descriptor("com.attson.image", "resource-2")
            .await
            .unwrap();
        let sql = rusqlite::Connection::open(store_root.join("registry.sqlite3")).unwrap();
        sql.execute("UPDATE installed_plugins SET permissions_json='[]'", [])
            .unwrap();
        assert!(!(resource.valid)());
        assert!(runtime
            .resource_descriptor("com.attson.image", "resource-1")
            .await
            .is_err());
        sql.execute(
            r#"UPDATE installed_plugins SET permissions_json='["host.image.process"]'"#,
            [],
        )
        .unwrap();
        runtime.disconnect("com.attson.image").await.unwrap();
        assert!(!(resource.valid)());
        let _ = stop.send(());
        server.await.unwrap();
    }

    #[tokio::test]
    async fn image_transport_errors_never_expose_service_paths() {
        let directory = tempdir().unwrap();
        let endpoint = directory.path().join("service.endpoint.json");
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        write_test_endpoint(&endpoint, listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (read, mut write) = stream.into_split();
            let mut reader = BufReader::new(read);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            let hello: Value = serde_json::from_str(&line).unwrap();
            write
                .write_all(
                    format!(
                        "{}\n",
                        json!({"kind":"handshake","requestId":hello["requestId"]})
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            line.clear();
            reader.read_line(&mut line).await.unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            write.write_all(format!("{}\n",json!({"kind":"error","requestId":request["requestId"],"error":{"code":"IMAGE_RESOURCE_INVALID","message":"Cannot read /private/service/cache.png","retryable":false}})).as_bytes()).await.unwrap();
        });
        let client =
            ServiceClient::connect(&endpoint, directory.path(), "com.attson.image", "test")
                .await
                .unwrap();
        let error = client
            .private_request("resource", json!({"resourceId":"id"}))
            .await
            .unwrap_err();
        assert!(!error.message.contains("/private"));
        assert_eq!(error.code, "IMAGE_RESOURCE_INVALID");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn image_transport_rejects_oversized_request_envelopes() {
        let directory = tempdir().unwrap();
        let endpoint = directory.path().join("service.endpoint.json");
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        write_test_endpoint(&endpoint, listener.local_addr().unwrap().port());
        let (stop, done) = oneshot::channel();
        let server = tokio::spawn(fake_persistent_service(
            listener,
            directory.path().to_string_lossy().into_owned(),
            "com.attson.image",
            1,
            done,
        ));
        let client =
            ServiceClient::connect(&endpoint, directory.path(), "com.attson.image", "test")
                .await
                .unwrap();
        let response = client
            .request("test.large", json!({"data":"x".repeat(2*1024*1024)}))
            .await;
        assert_eq!(
            response.err().map(|e| e.code),
            Some("HOST_MESSAGE_TOO_LARGE".into())
        );
        let _ = stop.send(());
        server.await.unwrap();
    }

    #[tokio::test]
    async fn initial_image_events_survive_subscription_and_legacy_shapes_are_preserved() {
        for app_id in [
            "com.attson.image",
            "com.attson.http",
            "com.attson.clipboard",
        ] {
            let directory = tempdir().unwrap();
            let endpoint = directory.path().join("service.endpoint.json");
            let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
            write_test_endpoint(&endpoint, listener.local_addr().unwrap().port());
            let (stop, done) = oneshot::channel::<()>();
            let event = json!({"type":"host.shortcuts.sync","entries":[]});
            let sent = event.clone();
            let server = tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let (read, mut write) = stream.into_split();
                let mut reader = BufReader::new(read);
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                let hello: Value = serde_json::from_str(&line).unwrap();
                write
                    .write_all(
                        format!(
                            "{}\n{}\n",
                            json!({"kind":"handshake","requestId":hello["requestId"]}),
                            json!({"kind":"event","event":sent})
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
                line.clear();
                reader.read_line(&mut line).await.unwrap();
                let ping: Value = serde_json::from_str(&line).unwrap();
                write
                    .write_all(
                        format!(
                            "{}\n",
                            json!({"kind":"response","requestId":ping["requestId"],"result":true})
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
                let _ = done.await;
            });
            let client = ServiceClient::connect(&endpoint, directory.path(), app_id, "test")
                .await
                .unwrap();
            client.request("test.barrier", json!({})).await.unwrap();
            let received =
                tokio::time::timeout(Duration::from_millis(100), client.subscribe().recv()).await;
            assert!(
                received.is_ok(),
                "initial service event was lost for {app_id}"
            );
            let expected = if app_id == "com.attson.image" {
                event
            } else {
                json!({"event":event})
            };
            assert_eq!(received.unwrap().unwrap(), expected);
            let _ = stop.send(());
            server.await.unwrap();
        }
    }

    fn native_service_store(
        store_root: &Path,
        service_bytes: &[u8],
        signed_bytes: &[u8],
    ) -> PluginStore {
        native_service_store_for(
            store_root,
            "com.attson.http",
            &["host.http.request", "host.http.stream", "host.http.data"],
            service_bytes,
            signed_bytes,
        )
    }

    fn native_service_store_for(
        store_root: &Path,
        app_id: &str,
        permissions: &[&str],
        service_bytes: &[u8],
        signed_bytes: &[u8],
    ) -> PluginStore {
        let store = PluginStore::open(store_root.to_path_buf()).unwrap();
        let version = "0.1.0-alpha.0";
        let plugin_root = store_root.join("apps").join(app_id).join(version);
        let service_entry = "native/service";
        std::fs::create_dir_all(plugin_root.join("native")).unwrap();
        std::fs::write(plugin_root.join(service_entry), service_bytes).unwrap();
        std::fs::write(plugin_root.join("index.html"), b"<!doctype html>").unwrap();
        let service_hash = hex::encode(Sha256::digest(signed_bytes));
        let files = json!({
            "index.html": hex::encode(Sha256::digest(b"<!doctype html>")),
            service_entry: service_hash
        });
        let native_service = json!({
            "entry": service_entry,
            "version": version,
            "sha256": service_hash,
            "protocolVersion": 1
        });
        let connection = rusqlite::Connection::open(store_root.join("registry.sqlite3")).unwrap();
        connection
            .execute(
                "INSERT INTO installed_plugins (
                    app_id, name, version, publisher_id, publisher_name, publisher_key_id,
                    entry, permissions_json, files_json, native_service_json, enabled, installed_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 1, ?11)",
                rusqlite::params![
                    app_id,
                    "Native Service Test",
                    version,
                    "attson",
                    "Attson",
                    "attool-p0-test",
                    "index.html",
                    serde_json::to_string(permissions).unwrap(),
                    files.to_string(),
                    native_service.to_string(),
                    "2026-11-13T00:00:00Z"
                ],
            )
            .unwrap();
        store
    }

    fn set_background_lifecycle(store_root: &Path, app_id: &str) {
        let metadata = json!({
            "entry": "native/service",
            "version": "0.1.0-alpha.0",
            "sha256": hex::encode(Sha256::digest(b"signed-service")),
            "protocolVersion": 1,
            "lifecycle": "background"
        });
        let connection = rusqlite::Connection::open(store_root.join("registry.sqlite3")).unwrap();
        connection
            .execute(
                "UPDATE installed_plugins SET native_service_json = ?1 WHERE app_id = ?2",
                rusqlite::params![metadata.to_string(), app_id],
            )
            .unwrap();
    }

    fn write_test_endpoint(path: &Path, port: u16) {
        std::fs::write(
            path,
            serde_json::to_vec(&json!({
                "port": port,
                "token": "secret-token",
                "serviceVersion": "0.1.0-alpha.0"
            }))
            .unwrap(),
        )
        .unwrap();
    }

    async fn fake_persistent_service(
        listener: TcpListener,
        data_directory: String,
        app_id: &'static str,
        generation: u64,
        mut stop: oneshot::Receiver<()>,
    ) {
        let (stream, _) = listener.accept().await.unwrap();
        let (read, mut write) = stream.into_split();
        let mut reader = BufReader::new(read);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let handshake: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(handshake["token"], "secret-token");
        assert_eq!(handshake["dataDirectory"], data_directory);
        assert_eq!(handshake["appId"], app_id);
        write
            .write_all(
                format!(
                    "{}\n",
                    json!({
                        "kind": "handshake",
                        "protocolVersion": 1,
                        "requestId": handshake["requestId"],
                        "appId": app_id,
                        "hostApi": "2.0.0",
                        "dataApi": "1.0.0",
                        "serviceApi": "1.0.0",
                        "schemaVersion": 1,
                        "migrationState": "ready",
                        "leaseState": "owner",
                        "capabilities": {}
                    })
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        loop {
            line.clear();
            tokio::select! {
                _ = &mut stop => break,
                read = reader.read_line(&mut line) => {
                    if read.unwrap() == 0 {
                        break;
                    }
                    let request: Value = serde_json::from_str(&line).unwrap();
                    write.write_all(format!(
                        "{}\n",
                        json!({
                            "kind": "response",
                            "requestId": request["requestId"],
                            "result": { "generation": generation }
                        })
                    ).as_bytes()).await.unwrap();
                }
            }
        }
    }

    async fn fake_service(listener: TcpListener, data_directory: String) {
        fake_service_for_app(listener, data_directory, "com.attson.http").await;
    }

    async fn fake_service_for_app(
        listener: TcpListener,
        data_directory: String,
        app_id: &'static str,
    ) {
        fake_service_for_app_inner(listener, data_directory, app_id, None).await;
    }

    async fn fake_service_for_app_with_barrier(
        listener: TcpListener,
        data_directory: String,
        app_id: &'static str,
        barrier: Arc<Barrier>,
    ) {
        fake_service_for_app_inner(listener, data_directory, app_id, Some(barrier)).await;
    }

    async fn fake_service_for_app_inner(
        listener: TcpListener,
        data_directory: String,
        app_id: &'static str,
        handshake_barrier: Option<Arc<Barrier>>,
    ) {
        let (stream, _) = listener.accept().await.unwrap();
        let (read, mut write) = stream.into_split();
        let mut reader = BufReader::new(read);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let handshake: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(handshake["kind"], "request");
        assert_eq!(handshake["token"], "secret-token");
        assert_eq!(handshake["dataDirectory"], data_directory);
        assert_eq!(handshake["appId"], app_id);
        let handshake_id = handshake["requestId"].as_str().unwrap();
        if let Some(barrier) = handshake_barrier {
            barrier.wait().await;
        }
        write
            .write_all(
                format!(
                    "{}\n",
                    json!({
                        "kind": "handshake",
                        "protocolVersion": 1,
                        "requestId": handshake_id,
                        "appId": app_id,
                        "hostApi": "2.0.0",
                        "dataApi": "1.0.0",
                        "serviceApi": "1.0.0",
                        "schemaVersion": 1,
                        "migrationState": "ready",
                        "leaseState": "owner",
                        "capabilities": {
                            "httpRequest": true,
                            "httpStream": true,
                            "dataStore": true,
                            "openapiImport": true
                        }
                    })
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        line.clear();
        reader.read_line(&mut line).await.unwrap();
        let request: serde_json::Value = serde_json::from_str(&line).unwrap();
        let request_id = request["requestId"].as_str().unwrap();
        write
            .write_all(
                format!(
                    "{}\n{}\n",
                    json!({
                        "kind": "event",
                        "sessionId": "session-1",
                        "generation": 3,
                        "message": { "kind": "open", "atMs": 1, "status": 200, "headers": [] }
                    }),
                    json!({
                        "kind": "response",
                        "requestId": request_id,
                        "result": [{"id": "tab-1"}]
                    })
                )
                .as_bytes(),
            )
            .await
            .unwrap();
    }
}
