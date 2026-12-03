use std::sync::atomic::AtomicBool;

use tokio::sync::OnceCell;

use super::*;

type ServiceResults = Vec<(String, Result<(), NativeServiceError>)>;

#[derive(Default)]
pub(super) struct HostLifecycle {
    closing: AtomicBool,
    startup: OnceCell<ServiceResults>,
    startup_errors: Mutex<HashMap<String, NativeServiceError>>,
    stopped: Mutex<HashSet<String>>,
}

impl NativeServiceRuntime {
    pub(super) fn ensure_host_open(&self) -> Result<(), NativeServiceError> {
        if self.lifecycle.closing.load(Ordering::Acquire) {
            return Err(NativeServiceError::new(
                "NATIVE_SERVICE_HOST_CLOSING",
                "The host is shutting down",
            ));
        }
        Ok(())
    }

    pub fn begin_shutdown(&self) {
        self.lifecycle.closing.store(true, Ordering::Release);
    }

    fn lifecycle_lock(&self, app_id: &str) -> Result<Arc<AsyncMutex<()>>, NativeServiceError> {
        let mut locks = self.connect_locks.lock().map_err(|_| {
            NativeServiceError::new(
                "NATIVE_SERVICE_STATE_LOCK_FAILED",
                "Native service state lock failed",
            )
        })?;
        Ok(Arc::clone(
            locks
                .entry(app_id.to_string())
                .or_insert_with(|| Arc::new(AsyncMutex::new(()))),
        ))
    }

    fn lifecycle_plugins(&self) -> Result<Vec<InstalledPlugin>, NativeServiceError> {
        let store = self.store.lock().map_err(|_| {
            NativeServiceError::new(
                "NATIVE_SERVICE_STORE_LOCK_FAILED",
                "Plugin store lock failed",
            )
        })?;
        Ok(store
            .list()
            .map_err(|error| NativeServiceError::new(error.code, error.message))?
            .into_iter()
            .filter(|plugin| plugin.native_service.is_some())
            .collect())
    }

    pub async fn prepare_host_session(&self) -> ServiceResults {
        self.lifecycle
            .startup
            .get_or_init(|| async {
                let plugins = match self.lifecycle_plugins() {
                    Ok(plugins) => plugins,
                    Err(error) => return vec![(String::new(), Err(error))],
                };
                join_all(plugins.into_iter().map(|plugin| async move {
                    let result = async {
                        let lock = self.lifecycle_lock(&plugin.app_id)?;
                        let _guard = lock.lock().await;
                        self.stop_inherited_service(&plugin).await
                    }
                    .await;
                    if let Err(error) = &result {
                        self.lifecycle
                            .startup_errors
                            .lock()
                            .unwrap_or_else(|error| error.into_inner())
                            .insert(plugin.app_id.clone(), error.clone());
                        self.record_status(NativeServiceStatus {
                            app_id: plugin.app_id.clone(),
                            state: "unavailable".to_string(),
                            error_code: Some(error.code.clone()),
                            message: Some(error.message.clone()),
                            correlation_id: Some(Uuid::new_v4().to_string()),
                            updated_at: Utc::now().timestamp_millis(),
                        });
                    }
                    (plugin.app_id, result)
                }))
                .await
            })
            .await
            .clone()
    }

    pub(super) async fn retry_startup_cleanup(
        &self,
        plugin: &InstalledPlugin,
    ) -> Result<(), NativeServiceError> {
        let failed = self
            .lifecycle
            .startup_errors
            .lock()
            .map_err(|_| {
                NativeServiceError::new(
                    "NATIVE_SERVICE_STATE_LOCK_FAILED",
                    "Native service state lock failed",
                )
            })?
            .contains_key(&plugin.app_id);
        if failed {
            self.stop_inherited_service(plugin).await?;
            self.lifecycle
                .startup_errors
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .remove(&plugin.app_id);
        }
        Ok(())
    }

    async fn stop_inherited_service(
        &self,
        plugin: &InstalledPlugin,
    ) -> Result<(), NativeServiceError> {
        timeout(Duration::from_secs(12), async {
            let data = data_directory_for(&self.app_data_root, &plugin.app_id)?;
            let endpoint = data.join("service.endpoint.json");
            let lock = data.join("service.lock");
            if !endpoint.exists() {
                if lock.exists() {
                    let lease = read_service_lease(&lock)?;
                    if self
                        .external_processes
                        .is_running(lease.pid)
                        .map_err(|error| stop_failed("Cannot inspect Native service", error))?
                    {
                        return Err(owner_unverified(
                            "Native service is running without a verifiable endpoint",
                        ));
                    }
                    cleanup_stopped_service_files(&endpoint, &lock, &lease.token)?;
                }
                return Ok(());
            }
            match ServiceClient::connect(
                &endpoint,
                &data,
                &plugin.app_id,
                &format!("attool-session-check-{}", Uuid::new_v4()),
            )
            .await
            {
                Ok(client) => {
                    let result = self.stop_previous_host_service(plugin, true).await;
                    drop(client);
                    result
                }
                Err(error) if error.code == "NATIVE_SERVICE_NOT_RUNNING" => {
                    let token = read_endpoint(&endpoint)?.token;
                    if lock.exists() {
                        let lease = read_service_lease(&lock)?;
                        if lease.token != token
                            || self
                                .external_processes
                                .is_running(lease.pid)
                                .map_err(|error| {
                                    stop_failed("Cannot inspect Native service", error)
                                })?
                        {
                            return Err(owner_unverified(
                                "Native service lease is still live or does not match the endpoint",
                            ));
                        }
                    }
                    cleanup_stopped_service_files(&endpoint, &lock, &token)
                }
                Err(error) => Err(error),
            }
        })
        .await
        .map_err(|_| {
            NativeServiceError::new(
                "NATIVE_SERVICE_STOP_TIMEOUT",
                "Native service did not stop before the host session timeout",
            )
        })?
    }

    pub async fn shutdown(&self) -> ServiceResults {
        self.begin_shutdown();
        let mut results = Vec::new();
        let plugins = match self.lifecycle_plugins() {
            Ok(plugins) => plugins,
            Err(error) => {
                results.push((String::new(), Err(error)));
                Vec::new()
            }
        };
        let mut apps: HashMap<String, Option<InstalledPlugin>> = plugins
            .into_iter()
            .map(|plugin| (plugin.app_id.clone(), Some(plugin)))
            .collect();
        for app_id in self
            .clients
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .keys()
        {
            apps.entry(app_id.clone()).or_insert(None);
        }
        results.extend(
            join_all(apps.into_iter().map(|(app_id, plugin)| async move {
                let result = self.stop_for_host_exit(&app_id, plugin.as_ref()).await;
                (app_id, result)
            }))
            .await,
        );
        results
    }

    async fn stop_for_host_exit(
        &self,
        app_id: &str,
        plugin: Option<&InstalledPlugin>,
    ) -> Result<(), NativeServiceError> {
        let lock = self.lifecycle_lock(app_id)?;
        let _guard = lock.lock().await;
        if self
            .lifecycle
            .stopped
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .contains(app_id)
        {
            return Ok(());
        }
        self.set_recovery_suppressed(app_id, true);
        let connected = self
            .clients
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(app_id);
        if let Some(mut connected) = connected {
            self.invalidate_generation(app_id, connected.generation);
            let result = if let Some(process) = connected.process.as_mut() {
                process.terminate().map_err(|error| {
                    stop_failed("Cannot stop Native service during host shutdown", error)
                })
            } else if let Some(plugin) = plugin {
                self.stop_inherited_service(plugin).await
            } else {
                Err(owner_unverified(
                    "Installed Native service metadata is unavailable",
                ))
            };
            if let Err(error) = result {
                self.clients
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .insert(app_id.to_string(), connected);
                return Err(error);
            }
        } else if let Some(plugin) = plugin {
            self.stop_inherited_service(plugin).await?;
        }
        self.record_disconnected(app_id);
        self.lifecycle
            .stopped
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(app_id.to_string());
        Ok(())
    }
}
