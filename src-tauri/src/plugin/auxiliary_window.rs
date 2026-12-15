use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tauri::{
    AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, PhysicalPosition, PhysicalSize,
    State, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};
use uuid::Uuid;

use super::{
    auxiliary_platform,
    auxiliary_policy::{
        clamp_pin, clamp_rect, layout, window_flags, FrameRequest, Rect, ShutdownPolicy,
        WindowPolicy, WindowRecord,
    },
    install::PluginStore,
};

const MAX_ACTIVATION_BYTES: usize = 64 * 1024;

#[derive(Clone, Default)]
struct NativeOpenIngress {
    apps: Arc<Mutex<HashMap<String, NativeOpenState>>>,
}

type NativeOpenWork = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;

#[derive(Default)]
struct NativeOpenState {
    epoch: u64,
    queued: VecDeque<NativeOpenWork>,
    draining: bool,
}

struct NativeOpenToken {
    app_id: String,
    epoch: u64,
    service_version: String,
    service_generation: u64,
    shortcut_activation: bool,
}

impl NativeOpenIngress {
    fn enqueue<F: std::future::Future<Output = ()> + Send + 'static>(
        &self,
        app_id: &str,
        service_version: &str,
        service_generation: u64,
        work: impl FnOnce(NativeOpenToken) -> F,
    ) -> Result<(), AuxiliaryWindowError> {
        let mut apps = self.apps.lock().map_err(|_| state_lock_error())?;
        let state = apps.entry(app_id.into()).or_default();
        let token = NativeOpenToken {
            app_id: app_id.into(),
            epoch: state.epoch,
            service_version: service_version.into(),
            service_generation,
            shortcut_activation: false,
        };
        state.queued.push_back(Box::pin(work(token)));
        if !state.draining {
            state.draining = true;
            let ingress = self.clone();
            let app_id = app_id.to_string();
            tauri::async_runtime::spawn(async move {
                while let Some(work) = ingress.next(&app_id) {
                    work.await;
                }
            });
        }
        Ok(())
    }

    fn next(&self, app_id: &str) -> Option<NativeOpenWork> {
        let mut apps = self.apps.lock().ok()?;
        let state = apps.get_mut(app_id)?;
        let work = state.queued.pop_front();
        if work.is_none() {
            state.draining = false;
        }
        work
    }

    fn invalidate(&self, app_id: &str) -> Result<(), AuxiliaryWindowError> {
        let mut apps = self.apps.lock().map_err(|_| state_lock_error())?;
        let state = apps.entry(app_id.into()).or_default();
        state.epoch += 1;
        state.queued.clear();
        Ok(())
    }

    fn invalidate_all(&self) {
        if let Ok(mut apps) = self.apps.lock() {
            for state in apps.values_mut() {
                state.epoch += 1;
                state.queued.clear();
            }
        }
    }

    fn is_current(&self, token: &NativeOpenToken, service_is_current: bool) -> bool {
        service_is_current
            && self.apps.lock().ok().is_some_and(|apps| {
                apps.get(&token.app_id)
                    .is_some_and(|state| state.epoch == token.epoch)
            })
    }
}

#[derive(Clone)]
pub struct AuxiliaryWindowRuntime {
    store: Arc<Mutex<PluginStore>>,
    coordinator: AuxiliaryOpenCoordinator,
    policy: Arc<Mutex<WindowPolicy>>,
    operation: Arc<Mutex<()>>,
    native_ingress: NativeOpenIngress,
    pub shutdown: Arc<ShutdownPolicy>,
}

#[derive(Clone)]
struct AuxiliaryOpenCoordinator {
    pending: Arc<Mutex<HashMap<WindowIdentity, AuxiliaryActivation>>>,
    locks: Arc<Mutex<HashMap<String, Arc<AsyncMutex<()>>>>>,
}

struct AuxiliaryOpenAttempt {
    coordinator: AuxiliaryOpenCoordinator,
    identity: WindowIdentity,
    activation_id: String,
    _guard: OwnedMutexGuard<()>,
    committed: bool,
}

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
struct WindowIdentity {
    app_id: String,
    window_id: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuxiliaryActivation {
    pub activation_id: String,
    pub app_id: String,
    pub window_id: String,
    pub payload: Value,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuxiliaryOpenResult {
    pub opened: bool,
    pub activation_id: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuxiliaryWindowError {
    pub code: String,
    pub message: String,
}

impl AuxiliaryWindowError {
    pub(super) fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

impl AuxiliaryOpenCoordinator {
    fn new() -> Self {
        Self {
            pending: Arc::new(Mutex::new(HashMap::new())),
            locks: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    async fn acquire(&self, app_id: &str) -> Result<OwnedMutexGuard<()>, AuxiliaryWindowError> {
        let open_lock = {
            let mut locks = self.locks.lock().map_err(|_| state_lock_error())?;
            Arc::clone(
                locks
                    .entry(app_id.to_string())
                    .or_insert_with(|| Arc::new(AsyncMutex::new(()))),
            )
        };
        Ok(open_lock.lock_owned().await)
    }
    fn publish(
        &self,
        identity: WindowIdentity,
        activation: AuxiliaryActivation,
        guard: OwnedMutexGuard<()>,
    ) -> Result<AuxiliaryOpenAttempt, AuxiliaryWindowError> {
        self.pending
            .lock()
            .map_err(|_| state_lock_error())?
            .insert(identity.clone(), activation.clone());
        Ok(AuxiliaryOpenAttempt {
            coordinator: self.clone(),
            identity,
            activation_id: activation.activation_id,
            _guard: guard,
            committed: false,
        })
    }

    fn latest(
        &self,
        identity: &WindowIdentity,
    ) -> Result<Option<AuxiliaryActivation>, AuxiliaryWindowError> {
        self.pending
            .lock()
            .map_err(|_| state_lock_error())
            .map(|pending| pending.get(identity).cloned())
    }

    fn acknowledge(
        &self,
        identity: &WindowIdentity,
        activation_id: &str,
    ) -> Result<bool, AuxiliaryWindowError> {
        let mut pending = self.pending.lock().map_err(|_| state_lock_error())?;
        if pending
            .get(identity)
            .is_some_and(|activation| activation.activation_id == activation_id)
        {
            pending.remove(identity);
            return Ok(true);
        }
        Ok(false)
    }

    fn remove_if_current(&self, identity: &WindowIdentity, activation_id: &str) {
        if let Ok(mut pending) = self.pending.lock() {
            if pending
                .get(identity)
                .is_some_and(|activation| activation.activation_id == activation_id)
            {
                pending.remove(identity);
            }
        }
    }

    fn clear_app(&self, app_id: &str) -> Result<(), AuxiliaryWindowError> {
        self.pending
            .lock()
            .map_err(|_| state_lock_error())?
            .retain(|identity, _| identity.app_id != app_id);
        Ok(())
    }
}

impl AuxiliaryOpenAttempt {
    fn commit(mut self) {
        self.committed = true;
    }
}

impl Drop for AuxiliaryOpenAttempt {
    fn drop(&mut self) {
        if !self.committed {
            self.coordinator
                .remove_if_current(&self.identity, &self.activation_id);
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum AuxiliaryControl {
    Close,
    Hide,
    Resize { width: f64, height: f64 },
    StartDrag,
    SetInputRegion { region: Option<Rect> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpenFailureDisposition {
    Destroy,
    Hide,
}

fn open_failure_disposition(created: bool) -> OpenFailureDisposition {
    if created {
        OpenFailureDisposition::Destroy
    } else {
        OpenFailureDisposition::Hide
    }
}

impl AuxiliaryWindowRuntime {
    pub fn new(store: PluginStore) -> Self {
        Self {
            store: Arc::new(Mutex::new(store)),
            coordinator: AuxiliaryOpenCoordinator::new(),
            policy: Arc::new(Mutex::new(WindowPolicy::default())),
            operation: Arc::new(Mutex::new(())),
            native_ingress: NativeOpenIngress::default(),
            shutdown: Arc::new(ShutdownPolicy::default()),
        }
    }

    async fn open_owned(
        &self,
        app: &AppHandle,
        app_id: &str,
        window_id: &str,
        payload: Value,
        owner: Option<(&str, &str)>,
        native: Option<&NativeOpenToken>,
    ) -> Result<AuxiliaryOpenResult, AuxiliaryWindowError> {
        if serde_json::to_vec(&payload)
            .map(|bytes| bytes.len() > MAX_ACTIVATION_BYTES)
            .unwrap_or(true)
        {
            return Err(AuxiliaryWindowError::new(
                "HOST_UI_PAYLOAD_TOO_LARGE",
                "Auxiliary window payload is too large",
            ));
        }
        if super::development::manifest_id(app_id) == "com.attson.image" {
            if !super::image_contract::valid_activation(
                window_id,
                &payload,
                native.is_some(),
                native.is_some_and(|token| token.shortcut_activation),
            ) {
                return Err(AuxiliaryWindowError::new(
                    "IMAGE_INVALID_PARAMS",
                    "Invalid image activation payload",
                ));
            }
            if window_id == "pin" {
                let services = app
                    .try_state::<super::http_service::NativeServiceRuntime>()
                    .ok_or_else(session_error)?;
                let (_, generation, _) = services
                    .resource_descriptor(
                        app_id,
                        payload["resourceId"].as_str().ok_or_else(session_error)?,
                    )
                    .await
                    .map_err(|_| session_error())?;
                if native.is_none_or(|token| token.service_generation != generation) {
                    return Err(session_error());
                }
            }
        }
        let gate = self.coordinator.acquire(app_id).await?;
        // Serialize publication with application/frame teardown, including native window creation.
        let _operation = self.operation.lock().map_err(|_| state_lock_error())?;
        if self.shutdown.is_closing()
            || native.is_some_and(|token| !self.native_open_is_current(app, token))
        {
            return Err(session_error());
        }
        if let Some((session, label)) = owner {
            let policy = self.policy.lock().map_err(|_| state_lock_error())?;
            if policy.authorize(session, label)?.app_id != app_id {
                return Err(session_error());
            }
        }
        let plugin = self
            .store
            .lock()
            .map_err(|_| state_lock_error())?
            .list()
            .map_err(|error| AuxiliaryWindowError::new(error.code, error.message))?
            .into_iter()
            .find(|plugin| plugin.app_id == app_id)
            .ok_or_else(|| {
                AuxiliaryWindowError::new(
                    "HOST_UI_PLUGIN_NOT_FOUND",
                    "Installed application was not found",
                )
            })?;
        if !plugin.enabled {
            return Err(AuxiliaryWindowError::new(
                "HOST_UI_PLUGIN_DISABLED",
                "Installed application is disabled",
            ));
        }
        if native.is_some_and(|token| token.service_version != plugin.version) {
            return Err(session_error());
        }
        if !plugin
            .permissions
            .iter()
            .any(|permission| permission == "host.ui.auxiliary")
        {
            return Err(AuxiliaryWindowError::new(
                "HOST_PERMISSION_DENIED",
                "Application is not allowed to open auxiliary windows",
            ));
        }
        let declaration = plugin.windows.get(window_id).ok_or_else(|| {
            AuxiliaryWindowError::new(
                "HOST_UI_WINDOW_NOT_DECLARED",
                "Auxiliary window is not declared by this application",
            )
        })?;
        let plan = self
            .policy
            .lock()
            .map_err(|_| state_lock_error())?
            .plan_open(app_id, window_id, declaration)?;
        for label in &plan.replace {
            self.close_label(app, label)?;
        }
        let label = plan.label;
        let native_window = app.get_webview_window(&label);
        if native_window.is_none() {
            self.forget_window(app, &label)?;
        }
        let instance_id = self
            .policy
            .lock()
            .map_err(|_| state_lock_error())?
            .instance_for_open(&label, native_window.is_some());
        let activation = AuxiliaryActivation {
            activation_id: Uuid::new_v4().to_string(),
            app_id: app_id.to_string(),
            window_id: window_id.to_string(),
            payload,
        };
        let identity = WindowIdentity {
            app_id: app_id.to_string(),
            window_id: label.clone(),
        };
        if native.is_some_and(|token| !self.native_open_is_current(app, token)) {
            return Err(session_error());
        }
        // The gate already serializes opens; publish before showing to cover the first handshake.
        let attempt = self
            .coordinator
            .publish(identity.clone(), activation.clone(), gate)?;
        let (window, created) = match native_window {
            Some(window) if !plan.created => (window, false),
            Some(_) => {
                return Err(AuxiliaryWindowError::new(
                    "HOST_UI_WINDOW_CREATE_FAILED",
                    "Auxiliary window identity is unavailable",
                ))
            }
            None => {
                let app_id_query = percent_encoding::utf8_percent_encode(
                    app_id,
                    percent_encoding::NON_ALPHANUMERIC,
                );
                let window_id_query = percent_encoding::utf8_percent_encode(
                    window_id,
                    percent_encoding::NON_ALPHANUMERIC,
                );
                let url = format!(
                    "index.html?pluginAppId={app_id_query}&pluginWindowId={window_id_query}&pluginWindowInstance={instance_id}"
                );
                let flags = window_flags(&declaration.presentation);
                let builder = WebviewWindowBuilder::new(app, &label, WebviewUrl::App(url.into()))
                    .title(format!(
                        "{}{} - {}",
                        plugin.name,
                        if super::development::identity(app_id).is_some() {
                            " DEV"
                        } else {
                            ""
                        },
                        window_id
                    ))
                    .visible(false)
                    .decorations(false)
                    .always_on_top(true)
                    .skip_taskbar(true)
                    .resizable(flags.resizable)
                    .transparent(flags.transparent)
                    .shadow(!flags.transparent);
                let builder = if matches!(
                    declaration.presentation.as_str(),
                    "fullscreenOverlay" | "floatingPin"
                ) {
                    builder.disable_drag_drop_handler()
                } else {
                    builder
                };
                let window = match builder.build() {
                    Ok(window) => window,
                    Err(_) => {
                        self.coordinator
                            .remove_if_current(&identity, &activation.activation_id);
                        return Err(AuxiliaryWindowError::new(
                            "HOST_UI_WINDOW_CREATE_FAILED",
                            "Cannot create auxiliary window",
                        ));
                    }
                };
                (window, true)
            }
        };
        let result = (|| {
            let (bounds, scale) =
                monitor_bounds(app, declaration.presentation == "fullscreenOverlay")?;
            let geometry = layout(&declaration.presentation, bounds)?;
            if declaration.presentation == "floatingPin" {
                window
                    .set_min_size(Some(LogicalSize::new(1.0, 1.0)))
                    .map_err(|_| layout_error())?;
                window
                    .set_max_size(Some(LogicalSize::new(
                        4096.0_f64.min(bounds.width),
                        4096.0_f64.min(bounds.height),
                    )))
                    .map_err(|_| layout_error())?;
            }
            if matches!(
                declaration.presentation.as_str(),
                "fullscreenOverlay" | "floatingPin"
            ) {
                apply_monitor_geometry(&window, geometry, scale)?;
            } else {
                apply_geometry(&window, geometry)?;
            }
            if declaration.presentation == "fullscreenOverlay" {
                if created {
                    auxiliary_platform::configure_overlay(app, &label)
                        .map_err(|_| layout_error())?;
                }
                auxiliary_platform::set_input_region(app, &label, None)
                    .map_err(|_| layout_error())?;
            }
            self.policy
                .lock()
                .map_err(|_| state_lock_error())?
                .windows
                .insert(
                    label.clone(),
                    WindowRecord {
                        instance_id: instance_id.clone(),
                        app_id: app_id.to_string(),
                        window_id: window_id.to_string(),
                        declaration: declaration.clone(),
                        owner_session: owner.map(|(session, _)| session.to_string()),
                        bounds,
                        scale,
                    },
                );
            if created {
                let runtime = self.clone();
                let app_handle = app.clone();
                let event_label = label.clone();
                let event_instance = instance_id.clone();
                window.on_window_event(move |event| {
                    if matches!(event, tauri::WindowEvent::Destroyed) {
                        let runtime = runtime.clone();
                        let app = app_handle.clone();
                        let label = event_label.clone();
                        let instance = event_instance.clone();
                        tauri::async_runtime::spawn_blocking(move || {
                            let _operation = runtime.operation.lock();
                            let _ = runtime.forget_instance(&app, &label, Some(&instance));
                        });
                    } else if matches!(
                        event,
                        tauri::WindowEvent::Moved(_) | tauri::WindowEvent::Resized(_)
                    ) {
                        let runtime = runtime.clone();
                        let app = app_handle.clone();
                        let label = event_label.clone();
                        tauri::async_runtime::spawn_blocking(move || {
                            let _operation = runtime.operation.lock();
                            let _ = runtime.constrain_pin(&app, &label);
                        });
                    }
                });
            }
            if native.is_some_and(|token| !self.native_open_is_current(app, token)) {
                return Err(session_error());
            }
            window.show().map_err(|_| {
                AuxiliaryWindowError::new(
                    "HOST_UI_WINDOW_SHOW_FAILED",
                    "Cannot show auxiliary window",
                )
            })?;
            let _ = window.set_focus();
            if native.is_some_and(|token| !self.native_open_is_current(app, token)) {
                return Err(session_error());
            }
            app.emit_to(&label, "plugin://auxiliary-activation", activation.clone())
                .map_err(|_| {
                    AuxiliaryWindowError::new(
                        "HOST_UI_WINDOW_ACTIVATE_FAILED",
                        "Cannot activate auxiliary window",
                    )
                })?;
            Ok(())
        })();
        if let Err(error) = result {
            self.coordinator
                .remove_if_current(&identity, &activation.activation_id);
            match open_failure_disposition(created) {
                OpenFailureDisposition::Destroy => {
                    let _ = self.close_label(app, &label);
                }
                OpenFailureDisposition::Hide => {
                    let _ = window.hide();
                }
            }
            return Err(error);
        }
        attempt.commit();
        Ok(AuxiliaryOpenResult {
            opened: true,
            activation_id: activation.activation_id,
        })
    }

    pub fn begin_frame(
        &self,
        app_id: &str,
        window: &WebviewWindow,
    ) -> Result<FrameRequest, AuxiliaryWindowError> {
        let url = window.url().map_err(|_| session_error())?;
        let instance = url
            .query_pairs()
            .find(|(key, _)| key == "pluginWindowInstance")
            .map(|(_, value)| value.into_owned());
        let _operation = self.operation.lock().map_err(|_| state_lock_error())?;
        if self.shutdown.is_closing() {
            return Err(session_error());
        }
        self.policy
            .lock()
            .map_err(|_| state_lock_error())?
            .begin_native_frame(app_id, window.label(), instance.as_deref())
    }

    pub fn bind_frame(
        &self,
        app: &AppHandle,
        request: &FrameRequest,
        session: &str,
        app_id: &str,
        label: &str,
        entry: &str,
        main_entry: &str,
    ) -> Result<(), AuxiliaryWindowError> {
        let _operation = self.operation.lock().map_err(|_| state_lock_error())?;
        if self.shutdown.is_closing() || app.get_webview_window(label).is_none() {
            return Err(session_error());
        }
        let current = self
            .store
            .lock()
            .map_err(|_| state_lock_error())?
            .list()
            .map_err(|_| session_error())?
            .into_iter()
            .find(|plugin| plugin.app_id == app_id && plugin.enabled && plugin.entry == main_entry)
            .ok_or_else(session_error)?;
        if entry != current.entry && !current.windows.values().any(|window| window.entry == entry) {
            return Err(session_error());
        }
        let displaced = self
            .policy
            .lock()
            .map_err(|_| state_lock_error())?
            .bind_requested(request, session, app_id, label, entry, main_entry)?;
        for previous in displaced {
            if let Some(runtime) = app.try_state::<super::http_service::NativeServiceRuntime>() {
                runtime.revoke_image_frame(&previous);
            }
            if let Some(runtime) = app.try_state::<super::commands::PluginRuntime>() {
                runtime.revoke_frame_session(&previous);
            }
            if let Some(webview) = app.try_state::<super::video_webview::VideoWebviewRuntime>() {
                webview.close_session_windows(app, &previous);
            }
            let children = self
                .policy
                .lock()
                .map_err(|_| state_lock_error())?
                .owned_by_session(&previous);
            if let Err(error) = try_each_window(children, |label| self.close_label(app, label)) {
                self.policy
                    .lock()
                    .map_err(|_| state_lock_error())?
                    .sessions
                    .remove(session);
                return Err(error);
            }
        }
        Ok(())
    }

    pub(super) fn authorize_frame_app(
        &self,
        session: &str,
        label: &str,
        app_id: &str,
    ) -> Result<(), AuxiliaryWindowError> {
        let policy = self.policy.lock().map_err(|_| state_lock_error())?;
        if policy.authorize(session, label)?.app_id != app_id {
            return Err(session_error());
        }
        Ok(())
    }
    pub(super) fn invalidate_native(&self, app_id: &str) {
        let _ = self.native_ingress.invalidate(app_id);
    }

    pub fn revoke_frame(
        &self,
        app: &AppHandle,
        session: &str,
        label: &str,
    ) -> Result<(), AuxiliaryWindowError> {
        let _operation = self.operation.lock().map_err(|_| state_lock_error())?;
        let owned = {
            let mut policy = self.policy.lock().map_err(|_| state_lock_error())?;
            policy.authorize(session, label)?;
            policy.sessions.remove(session);
            policy.owned_by_session(session)
        };
        if let Some(runtime) = app.try_state::<super::http_service::NativeServiceRuntime>() {
            runtime.revoke_image_frame(session);
        }
        if let Some(webview) = app.try_state::<super::video_webview::VideoWebviewRuntime>() {
            webview.close_session_windows(app, session);
        }
        try_each_window(owned, |label| self.close_label(app, label))
    }

    fn forget_window(&self, app: &AppHandle, label: &str) -> Result<(), AuxiliaryWindowError> {
        self.forget_instance(app, label, None)
    }
    fn forget_instance(
        &self,
        app: &AppHandle,
        label: &str,
        instance: Option<&str>,
    ) -> Result<(), AuxiliaryWindowError> {
        let (sessions, record) = {
            let mut policy = self.policy.lock().map_err(|_| state_lock_error())?;
            let record = policy.windows.get(label).cloned();
            let Some(sessions) = policy.remove_window(label, instance) else {
                return Ok(());
            };
            (sessions, record)
        };
        auxiliary_platform::forget(label);
        if let Some(record) = record {
            self.coordinator
                .pending
                .lock()
                .map_err(|_| state_lock_error())?
                .remove(&WindowIdentity {
                    app_id: record.app_id,
                    window_id: label.to_string(),
                });
        }
        let mut children = Vec::new();
        for session in sessions {
            if let Some(runtime) = app.try_state::<super::http_service::NativeServiceRuntime>() {
                runtime.revoke_image_frame(&session);
            }
            if let Some(runtime) = app.try_state::<super::commands::PluginRuntime>() {
                runtime.revoke_frame_session(&session);
            }
            if let Some(webview) = app.try_state::<super::video_webview::VideoWebviewRuntime>() {
                webview.close_session_windows(app, &session);
            }
            children.extend(
                self.policy
                    .lock()
                    .map_err(|_| state_lock_error())?
                    .owned_by_session(&session),
            );
        }
        try_each_window(children, |label| self.close_label(app, label))
    }

    fn close_label(&self, app: &AppHandle, label: &str) -> Result<(), AuxiliaryWindowError> {
        let revoked = self.forget_window(app, label);
        let closed = if let Some(window) = app.get_webview_window(label) {
            window.destroy().map_err(|_| {
                AuxiliaryWindowError::new(
                    "HOST_UI_WINDOW_CLOSE_FAILED",
                    "Cannot close auxiliary window",
                )
            })
        } else {
            Ok(())
        };
        revoked.and(closed)
    }

    pub fn close_for_app(&self, app: &AppHandle, app_id: &str) -> Result<(), AuxiliaryWindowError> {
        let _operation = self.operation.lock().map_err(|_| state_lock_error())?;
        self.close_app_locked(app, app_id)
    }
    fn close_app_locked(&self, app: &AppHandle, app_id: &str) -> Result<(), AuxiliaryWindowError> {
        self.native_ingress.invalidate(app_id)?;
        if let Some(shortcuts) = app.try_state::<super::shortcuts::ShortcutRuntime>() {
            shortcuts.clear_app(app, app_id);
        }
        if let Some(runtime) = app.try_state::<super::commands::PluginRuntime>() {
            runtime.revoke_app_resources(app_id);
        }
        if let Some(webview) = app.try_state::<super::video_webview::VideoWebviewRuntime>() {
            webview.close_app_windows(app, app_id);
        }
        let (labels, sessions) = self
            .policy
            .lock()
            .map_err(|_| state_lock_error())?
            .revoke_app(app_id);
        for session in sessions {
            if let Some(runtime) = app.try_state::<super::http_service::NativeServiceRuntime>() {
                runtime.revoke_image_frame(&session);
            }
            if let Some(runtime) = app.try_state::<super::commands::PluginRuntime>() {
                runtime.revoke_frame_session(&session);
            }
            if let Some(webview) = app.try_state::<super::video_webview::VideoWebviewRuntime>() {
                webview.close_session_windows(app, &session);
            }
        }
        let closed = try_each_window(labels, |label| self.close_label(app, label));
        self.coordinator.clear_app(app_id)?;
        closed
    }

    pub fn close_all(&self, app: &AppHandle) {
        let _operation = self
            .operation
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        self.native_ingress.invalidate_all();
        if let Some(shortcuts) = app.try_state::<super::shortcuts::ShortcutRuntime>() {
            shortcuts.clear_all(app);
        }
        if let Some(webview) = app.try_state::<super::video_webview::VideoWebviewRuntime>() {
            webview.close_all_windows(app);
        }
        let apps = self
            .policy
            .lock()
            .map(|policy| {
                policy
                    .windows
                    .values()
                    .map(|record| record.app_id.clone())
                    .chain(
                        policy
                            .sessions
                            .values()
                            .map(|binding| binding.app_id.clone()),
                    )
                    .collect::<std::collections::BTreeSet<_>>()
            })
            .unwrap_or_default();
        for app_id in apps {
            let _ = self.close_app_locked(app, &app_id);
        }
    }

    pub fn latest_activation(
        &self,
        app_id: &str,
        instance: &str,
    ) -> Result<Option<AuxiliaryActivation>, AuxiliaryWindowError> {
        self.coordinator.latest(&WindowIdentity {
            app_id: app_id.to_string(),
            window_id: instance.to_string(),
        })
    }
    pub fn acknowledge(
        &self,
        app_id: &str,
        instance: &str,
        activation_id: &str,
    ) -> Result<bool, AuxiliaryWindowError> {
        self.coordinator.acknowledge(
            &WindowIdentity {
                app_id: app_id.to_string(),
                window_id: instance.to_string(),
            },
            activation_id,
        )
    }
    fn require_current_window(&self, record: &WindowRecord) -> Result<(), AuxiliaryWindowError> {
        let valid = self
            .store
            .lock()
            .map_err(|_| state_lock_error())?
            .list()
            .map_err(|_| session_error())?
            .into_iter()
            .any(|plugin| {
                plugin.app_id == record.app_id
                    && plugin.enabled
                    && plugin
                        .permissions
                        .iter()
                        .any(|permission| permission == "host.ui.auxiliary")
                    && plugin.windows.get(&record.window_id) == Some(&record.declaration)
            });
        if valid {
            Ok(())
        } else {
            Err(session_error())
        }
    }
    fn instance_owner(&self, label: &str) -> Result<String, AuxiliaryWindowError> {
        let record = self
            .policy
            .lock()
            .map_err(|_| state_lock_error())?
            .windows
            .get(label)
            .cloned()
            .ok_or_else(session_error)?;
        self.require_current_window(&record)?;
        Ok(record.app_id)
    }
    fn constrain_pin(&self, app: &AppHandle, label: &str) -> Result<(), AuxiliaryWindowError> {
        let record = self
            .policy
            .lock()
            .map_err(|_| state_lock_error())?
            .windows
            .get(label)
            .cloned();
        let Some(record) = record.filter(|record| record.declaration.presentation == "floatingPin")
        else {
            return Ok(());
        };
        let Some(window) = app.get_webview_window(label) else {
            return Ok(());
        };
        let size = window
            .inner_size()
            .map_err(|_| layout_error())?
            .to_logical::<f64>(record.scale);
        let position = window
            .outer_position()
            .map_err(|_| layout_error())?
            .to_logical::<f64>(record.scale);
        let geometry = clamp_pin(
            Rect {
                x: position.x,
                y: position.y,
                width: size.width.clamp(1.0, 4096.0),
                height: size.height.clamp(1.0, 4096.0),
            },
            record.bounds,
        )?;
        if (position.x - geometry.x).abs() > 0.5
            || (position.y - geometry.y).abs() > 0.5
            || (size.width - geometry.width).abs() > 0.5
            || (size.height - geometry.height).abs() > 0.5
        {
            apply_monitor_geometry(&window, geometry, record.scale)?;
        }
        Ok(())
    }

    fn control(
        &self,
        app: &AppHandle,
        window: &WebviewWindow,
        session: &str,
        control: AuxiliaryControl,
    ) -> Result<Value, AuxiliaryWindowError> {
        let _operation = self.operation.lock().map_err(|_| state_lock_error())?;
        let action = match control {
            AuxiliaryControl::Close => "close",
            AuxiliaryControl::Hide => "hide",
            AuxiliaryControl::Resize { .. } => "resize",
            AuxiliaryControl::StartDrag => "drag",
            AuxiliaryControl::SetInputRegion { .. } => "input-region",
        };
        let record = self
            .policy
            .lock()
            .map_err(|_| state_lock_error())?
            .control(session, window.label(), action)?
            .clone();
        self.require_current_window(&record)?;
        match control {
            AuxiliaryControl::Close => {
                self.close_label(app, window.label())?;
                Ok(json!({"closed":true}))
            }
            AuxiliaryControl::Hide => {
                window.hide().map_err(|_| {
                    AuxiliaryWindowError::new(
                        "HOST_UI_WINDOW_HIDE_FAILED",
                        "Cannot hide auxiliary window",
                    )
                })?;
                Ok(json!({"hidden":true}))
            }
            AuxiliaryControl::Resize { width, height } => {
                let position = window
                    .outer_position()
                    .map_err(|_| layout_error())?
                    .to_logical::<f64>(record.scale);
                let geometry = clamp_pin(
                    Rect {
                        x: position.x,
                        y: position.y,
                        width,
                        height,
                    },
                    record.bounds,
                )?;
                apply_monitor_geometry(window, geometry, record.scale)?;
                Ok(json!({"resized":true,"width":geometry.width,"height":geometry.height}))
            }
            AuxiliaryControl::StartDrag => {
                window.start_dragging().map_err(|_| layout_error())?;
                Ok(json!({"started":true}))
            }
            AuxiliaryControl::SetInputRegion { region } => {
                let region = region
                    .map(|region| {
                        clamp_rect(
                            region,
                            Rect {
                                x: 0.0,
                                y: 0.0,
                                width: record.bounds.width,
                                height: record.bounds.height,
                            },
                        )
                    })
                    .transpose()?;
                auxiliary_platform::set_input_region(
                    app,
                    window.label(),
                    region.map(|rect| {
                        (
                            rect.x as i32,
                            rect.y as i32,
                            rect.width as i32,
                            rect.height as i32,
                        )
                    }),
                )
                .map_err(|_| layout_error())?;
                Ok(json!({"updated":true}))
            }
        }
    }

    fn native_open_is_current(&self, app: &AppHandle, token: &NativeOpenToken) -> bool {
        let service_is_current = app
            .try_state::<super::http_service::NativeServiceRuntime>()
            .is_some_and(|runtime| {
                runtime
                    .current_plugin(
                        &token.app_id,
                        &token.service_version,
                        token.service_generation,
                    )
                    .ok()
                    .is_some_and(|plugin| {
                        !token.shortcut_activation
                            || plugin
                                .native_service
                                .as_ref()
                                .is_some_and(|service| service.lifecycle == "background")
                                && plugin.permissions.iter().any(|p| p == "host.ui.shortcuts")
                    })
            });
        !self.shutdown.is_closing() && self.native_ingress.is_current(token, service_is_current)
    }

    #[cfg(target_os = "linux")]
    pub(crate) async fn open_external(
        &self,
        app: &AppHandle,
        app_id: &str,
        window_id: &str,
    ) -> Result<(), AuxiliaryWindowError> {
        let plugin = self
            .store
            .lock()
            .map_err(|_| state_lock_error())?
            .list()
            .map_err(|_| session_error())?
            .into_iter()
            .find(|plugin| {
                plugin.app_id == app_id
                    && plugin.enabled
                    && plugin.windows.contains_key(window_id)
                    && plugin.permissions.iter().any(|p| p == "host.ui.auxiliary")
            })
            .ok_or_else(session_error)?;
        if plugin.permissions.iter().any(|p| p == "host.ui.shortcuts") {
            if !plugin
                .native_service
                .as_ref()
                .is_some_and(|service| service.lifecycle == "background")
            {
                return Err(session_error());
            }
            let services = app
                .try_state::<super::http_service::NativeServiceRuntime>()
                .ok_or_else(session_error)?;
            services
                .connect(app_id)
                .await
                .map_err(|_| session_error())?;
            let (version, generation) = services.live_identity(app_id).ok_or_else(session_error)?;
            self.route_shortcut_activation(app, app_id, &version, generation, window_id);
            Ok(())
        } else {
            self.open_owned(
                app,
                app_id,
                window_id,
                json!({"source":"systemShortcut"}),
                None,
                None,
            )
            .await
            .map(|_| ())
        }
    }

    pub(super) fn route_shortcut_activation(
        &self,
        app: &AppHandle,
        app_id: &str,
        version: &str,
        generation: u64,
        window_id: &str,
    ) {
        let runtime = self.clone();
        let app = app.clone();
        let app_id = app_id.to_string();
        let queued_app = app_id.clone();
        let window_id = window_id.to_string();
        let _ = self
            .native_ingress
            .enqueue(&queued_app, version, generation, move |mut token| {
                token.shortcut_activation = true;
                async move {
                    if let Err(error) = runtime
                        .open_owned(
                            &app,
                            &app_id,
                            &window_id,
                            json!({"source":"globalShortcut"}),
                            None,
                            Some(&token),
                        )
                        .await
                    {
                        eprintln!("Cannot activate shortcut window [{}]", error.code);
                    }
                }
            });
    }

    pub fn route_native_event(
        &self,
        app: &AppHandle,
        app_id: &str,
        service_version: &str,
        service_generation: u64,
        event: Value,
    ) {
        if super::development::manifest_id(app_id) == "com.attson.image"
            && !super::frame_resource::public_image_value(&event)
        {
            return;
        }
        if event.get("type").and_then(Value::as_str) == Some("host.shortcuts.sync") {
            let runtime = self.clone();
            let app = app.clone();
            let app_id = app_id.to_string();
            let queued_app = app_id.clone();
            let _ = self.native_ingress.enqueue(
                &queued_app,
                service_version,
                service_generation,
                move |token| async move {
                    if runtime.native_open_is_current(&app, &token) {
                        if let Some(shortcuts) =
                            app.try_state::<super::shortcuts::ShortcutRuntime>()
                        {
                            shortcuts.sync(
                                &app,
                                &app_id,
                                &token.service_version,
                                token.service_generation,
                                event,
                            );
                        }
                    }
                },
            );
            return;
        }
        if event.get("type").and_then(Value::as_str) == Some("host.ui.open") {
            let Some(window_id) = event.get("windowId").and_then(Value::as_str) else {
                return;
            };
            if event.as_object().is_none_or(|object| {
                object
                    .keys()
                    .any(|key| !matches!(key.as_str(), "type" | "windowId" | "payload"))
            }) {
                return;
            }
            let payload = event.get("payload").cloned().unwrap_or_else(|| json!({}));
            let runtime = self.clone();
            let app = app.clone();
            let app_id = app_id.to_string();
            let window_id = window_id.to_string();
            let queued_app_id = app_id.clone();
            let enqueued = self.native_ingress.enqueue(
                &queued_app_id,
                service_version,
                service_generation,
                move |token| async move {
                    if let Err(error) = runtime
                        .open_owned(&app, &app_id, &window_id, payload, None, Some(&token))
                        .await
                    {
                        eprintln!(
                            "cannot open auxiliary window [{}]: {}",
                            error.code, error.message
                        );
                    }
                },
            );
            if let Err(error) = enqueued {
                eprintln!(
                    "cannot queue auxiliary open [{}]: {}",
                    error.code, error.message
                );
            }
            return;
        }
        let envelope = json!({"appId":app_id,"event":event});
        let _ = app.emit_to("main", "plugin://native-service-event", &envelope);
        let labels = self
            .policy
            .lock()
            .map(|policy| {
                policy
                    .windows
                    .iter()
                    .filter(|(_, record)| record.app_id == app_id)
                    .map(|(label, _)| label.clone())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        for label in labels {
            let _ = app.emit_to(&label, "plugin://native-service-event", &envelope);
        }
    }
}

pub(super) fn auxiliary_window_label(app_id: &str, window_id: &str) -> String {
    let digest = hex::encode(Sha256::digest(format!("{app_id}\0{window_id}").as_bytes()));
    format!("plugin-aux-{}", &digest[..24])
}

fn monitor_bounds(app: &AppHandle, fullscreen: bool) -> Result<(Rect, f64), AuxiliaryWindowError> {
    let monitor = app
        .primary_monitor()
        .map_err(|_| {
            AuxiliaryWindowError::new(
                "HOST_UI_MONITOR_UNAVAILABLE",
                "Cannot inspect primary monitor",
            )
        })?
        .or_else(|| app.available_monitors().ok()?.into_iter().next())
        .ok_or_else(|| {
            AuxiliaryWindowError::new(
                "HOST_UI_MONITOR_UNAVAILABLE",
                "No monitor is available for the auxiliary window",
            )
        })?;
    let scale = monitor.scale_factor();
    let work_area = monitor.work_area();
    let (position, size) = if fullscreen {
        (monitor.position(), monitor.size())
    } else {
        (&work_area.position, &work_area.size)
    };
    Ok((
        Rect {
            x: position.x as f64 / scale,
            y: position.y as f64 / scale,
            width: size.width as f64 / scale,
            height: size.height as f64 / scale,
        },
        scale,
    ))
}
fn apply_monitor_geometry(
    window: &WebviewWindow,
    geometry: Rect,
    scale: f64,
) -> Result<(), AuxiliaryWindowError> {
    window
        .set_size(PhysicalSize::new(
            (geometry.width * scale).round() as u32,
            (geometry.height * scale).round() as u32,
        ))
        .and_then(|_| {
            window.set_position(PhysicalPosition::new(
                (geometry.x * scale).round() as i32,
                (geometry.y * scale).round() as i32,
            ))
        })
        .map_err(|_| layout_error())
}
fn apply_geometry(window: &WebviewWindow, geometry: Rect) -> Result<(), AuxiliaryWindowError> {
    window
        .set_size(LogicalSize::new(geometry.width, geometry.height))
        .and_then(|_| window.set_position(LogicalPosition::new(geometry.x, geometry.y)))
        .map_err(|_| layout_error())
}
fn session_error() -> AuxiliaryWindowError {
    AuxiliaryWindowError::new(
        "HOST_UI_SESSION_INVALID",
        "Auxiliary session is unavailable",
    )
}
fn layout_error() -> AuxiliaryWindowError {
    AuxiliaryWindowError::new(
        "HOST_UI_WINDOW_LAYOUT_FAILED",
        "Cannot configure auxiliary window",
    )
}

fn try_each_window(
    labels: Vec<String>,
    mut action: impl FnMut(&str) -> Result<(), AuxiliaryWindowError>,
) -> Result<(), AuxiliaryWindowError> {
    let mut first_error = None;
    for label in labels {
        if let Err(error) = action(&label) {
            first_error.get_or_insert(error);
        }
    }
    first_error.map_or(Ok(()), Err)
}

fn state_lock_error() -> AuxiliaryWindowError {
    AuxiliaryWindowError::new(
        "HOST_UI_STATE_LOCK_FAILED",
        "Auxiliary window state lock failed",
    )
}

#[tauri::command]
pub async fn plugin_open_auxiliary_window(
    app_id: String,
    window_id: String,
    payload: Value,
    session_id: String,
    runtime: State<'_, AuxiliaryWindowRuntime>,
    app: AppHandle,
    window: WebviewWindow,
) -> Result<AuxiliaryOpenResult, AuxiliaryWindowError> {
    runtime
        .open_owned(
            &app,
            &app_id,
            &window_id,
            payload,
            Some((&session_id, window.label())),
            None,
        )
        .await
}
#[tauri::command]
pub fn plugin_get_auxiliary_activation(
    session_id: String,
    runtime: State<'_, AuxiliaryWindowRuntime>,
    window: WebviewWindow,
) -> Result<Option<AuxiliaryActivation>, AuxiliaryWindowError> {
    runtime
        .policy
        .lock()
        .map_err(|_| state_lock_error())?
        .authorize(&session_id, window.label())?;
    let app_id = runtime.instance_owner(window.label())?;
    runtime.latest_activation(&app_id, window.label())
}
#[tauri::command]
pub fn plugin_ack_auxiliary_activation(
    activation_id: String,
    session_id: String,
    runtime: State<'_, AuxiliaryWindowRuntime>,
    window: WebviewWindow,
) -> Result<bool, AuxiliaryWindowError> {
    runtime
        .policy
        .lock()
        .map_err(|_| state_lock_error())?
        .authorize(&session_id, window.label())?;
    let app_id = runtime.instance_owner(window.label())?;
    runtime.acknowledge(&app_id, window.label(), &activation_id)
}
#[tauri::command]
pub async fn plugin_auxiliary_control(
    session_id: String,
    control: AuxiliaryControl,
    runtime: State<'_, AuxiliaryWindowRuntime>,
    app: AppHandle,
    window: WebviewWindow,
) -> Result<Value, AuxiliaryWindowError> {
    let runtime = runtime.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        runtime.control(&app, &window, &session_id, control)
    })
    .await
    .map_err(|_| state_lock_error())?
}

#[cfg(test)]
mod tests {
    use super::{
        auxiliary_window_label, open_failure_disposition, AuxiliaryActivation, AuxiliaryControl,
        AuxiliaryOpenCoordinator, AuxiliaryWindowRuntime, OpenFailureDisposition, WindowIdentity,
    };
    use super::{AuxiliaryOpenAttempt, AuxiliaryWindowError};
    async fn begin(
        coordinator: &AuxiliaryOpenCoordinator,
        identity: WindowIdentity,
        activation: AuxiliaryActivation,
    ) -> Result<AuxiliaryOpenAttempt, AuxiliaryWindowError> {
        let guard = coordinator.acquire(&identity.app_id).await?;
        coordinator.publish(identity, activation, guard)
    }
    use futures_util::poll;

    #[test]
    fn retained_overlay_control_has_a_distinct_hide_command() {
        let control: AuxiliaryControl =
            serde_json::from_value(serde_json::json!({"kind":"hide"})).unwrap();
        assert!(matches!(control, AuxiliaryControl::Hide));
    }

    #[test]
    fn failed_reused_open_is_hidden_while_failed_new_window_is_destroyed() {
        assert_eq!(
            open_failure_disposition(false),
            OpenFailureDisposition::Hide
        );
        assert_eq!(
            open_failure_disposition(true),
            OpenFailureDisposition::Destroy
        );
    }
    use std::task::Poll;
    use tokio::time::{timeout, Duration};

    #[tokio::test]
    async fn native_ingress_cleanup_discards_queued_work_and_allows_new_generation() {
        for shutdown in [false, true] {
            let ingress = super::NativeOpenIngress::default();
            let (started, first_started) = tokio::sync::oneshot::channel();
            let (resume, first_resume) = tokio::sync::oneshot::channel();
            ingress
                .enqueue("app", "1", 1, move |_| async move {
                    let _ = started.send(());
                    let _ = first_resume.await;
                })
                .unwrap();
            first_started.await.unwrap();
            let (queued_started, queued) = tokio::sync::oneshot::channel();
            ingress
                .enqueue("app", "1", 1, move |_| async move {
                    let _ = queued_started.send(());
                })
                .unwrap();
            let (other_done, other) = tokio::sync::oneshot::channel();
            ingress
                .enqueue("other", "1", 1, move |_| async move {
                    let _ = other_done.send(());
                })
                .unwrap();
            timeout(Duration::from_secs(1), other)
                .await
                .unwrap()
                .unwrap();
            if shutdown {
                ingress.invalidate_all();
            } else {
                ingress.invalidate("app").unwrap();
            }
            let cancelled = timeout(Duration::from_millis(100), queued).await;
            resume.send(()).unwrap();
            assert!(
                matches!(cancelled, Ok(Err(_))),
                "cleanup must discard work before its executor runs"
            );

            let (fresh_done, fresh) = tokio::sync::oneshot::channel();
            let fresh_ingress = ingress.clone();
            ingress
                .enqueue("app", "1", 2, move |token| async move {
                    let _ = fresh_done.send(fresh_ingress.is_current(&token, true));
                })
                .unwrap();
            assert!(timeout(Duration::from_secs(1), fresh)
                .await
                .unwrap()
                .unwrap());
        }
    }

    #[tokio::test]
    async fn native_ingress_keeps_receipt_order_when_first_open_is_delayed() {
        let ingress = super::NativeOpenIngress::default();
        let observed = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let (started, first_started) = tokio::sync::oneshot::channel();
        let (resume, first_resume) = tokio::sync::oneshot::channel();
        let first_observed = observed.clone();
        ingress
            .enqueue("app", "1", 1, move |_| async move {
                started.send(()).unwrap();
                first_resume.await.unwrap();
                first_observed.lock().unwrap().push("first");
            })
            .unwrap();
        first_started.await.unwrap();
        let (second_done, mut second_completed) = tokio::sync::oneshot::channel();
        let second_observed = observed.clone();
        ingress
            .enqueue("app", "1", 1, move |_| async move {
                second_observed.lock().unwrap().push("second");
                second_done.send(()).unwrap();
            })
            .unwrap();
        let overtook = timeout(Duration::from_millis(50), &mut second_completed)
            .await
            .is_ok();
        resume.send(()).unwrap();
        if !overtook {
            second_completed.await.unwrap();
        }
        assert!(
            !overtook,
            "the second event must wait even when its worker could run first"
        );
        assert_eq!(*observed.lock().unwrap(), ["first", "second"]);
    }

    #[tokio::test]
    async fn native_ingress_rejects_inflight_work_after_application_replacement() {
        let ingress = super::NativeOpenIngress::default();
        let (started, first_started) = tokio::sync::oneshot::channel();
        let (resume, first_resume) = tokio::sync::oneshot::channel();
        let (finished, publication) = tokio::sync::oneshot::channel();
        let pending_ingress = ingress.clone();
        ingress
            .enqueue("app", "1", 1, move |token| async move {
                started.send(()).unwrap();
                first_resume.await.unwrap();
                finished
                    .send(pending_ingress.is_current(&token, true))
                    .unwrap();
            })
            .unwrap();
        first_started.await.unwrap();
        ingress.invalidate("app").unwrap();
        resume.send(()).unwrap();
        assert!(
            !publication.await.unwrap(),
            "the old payload must not publish into the replacement package"
        );
    }

    #[tokio::test]
    async fn native_ingress_rejects_a_replaced_service_generation() {
        let ingress = super::NativeOpenIngress::default();
        let service_generation = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(1));
        let (started, first_started) = tokio::sync::oneshot::channel();
        let (resume, first_resume) = tokio::sync::oneshot::channel();
        let (finished, publication) = tokio::sync::oneshot::channel();
        let pending_ingress = ingress.clone();
        let current_generation = service_generation.clone();
        ingress
            .enqueue("app", "1", 1, move |token| async move {
                started.send(()).unwrap();
                first_resume.await.unwrap();
                let same_service = token.service_generation
                    == current_generation.load(std::sync::atomic::Ordering::SeqCst);
                finished
                    .send(pending_ingress.is_current(&token, same_service))
                    .unwrap();
            })
            .unwrap();
        first_started.await.unwrap();
        service_generation.store(2, std::sync::atomic::Ordering::SeqCst);
        resume.send(()).unwrap();
        assert!(
            !publication.await.unwrap(),
            "a same-version service reconnect must invalidate old events"
        );
    }

    fn activation(app_id: &str, window_id: &str, activation_id: &str) -> AuxiliaryActivation {
        AuxiliaryActivation {
            activation_id: activation_id.to_string(),
            app_id: app_id.to_string(),
            window_id: window_id.to_string(),
            payload: serde_json::json!({ "activationId": activation_id }),
        }
    }

    #[test]
    fn cleanup_attempts_every_owned_window_even_if_one_native_close_fails() {
        let mut closed = Vec::new();
        let result =
            super::try_each_window(vec!["one".into(), "two".into(), "three".into()], |label| {
                closed.push(label.to_string());
                if label == "one" {
                    Err(AuxiliaryWindowError::new("CLOSE_FAILED", "Close failed"))
                } else {
                    Ok(())
                }
            });
        assert!(result.is_err());
        assert_eq!(closed, ["one", "two", "three"]);
    }
    #[test]
    fn window_labels_are_stable_and_scoped_to_the_full_identity() {
        let history = auxiliary_window_label("com.attson.clipboard", "history");
        assert_eq!(
            history,
            auxiliary_window_label("com.attson.clipboard", "history")
        );
        assert_ne!(
            history,
            auxiliary_window_label("com.attson.clipboard", "preview")
        );
        assert_ne!(
            history,
            auxiliary_window_label("com.example.clipboard", "history")
        );
        assert!(history.starts_with("plugin-aux-"));
    }

    #[test]
    fn acknowledgement_cannot_remove_a_newer_activation() {
        let directory = tempfile::tempdir().unwrap();
        let store =
            crate::plugin::install::PluginStore::open(directory.path().join("plugins")).unwrap();
        let runtime = AuxiliaryWindowRuntime::new(store);
        let identity = WindowIdentity {
            app_id: "com.attson.clipboard".to_string(),
            window_id: "history".to_string(),
        };
        runtime.coordinator.pending.lock().unwrap().insert(
            identity,
            AuxiliaryActivation {
                activation_id: "newer".to_string(),
                app_id: "com.attson.clipboard".to_string(),
                window_id: "history".to_string(),
                payload: serde_json::json!({ "itemId": "2" }),
            },
        );

        assert!(!runtime
            .acknowledge("com.attson.clipboard", "history", "older")
            .unwrap());
        assert_eq!(
            runtime
                .latest_activation("com.attson.clipboard", "history")
                .unwrap()
                .unwrap()
                .activation_id,
            "newer"
        );
    }

    #[test]
    fn clearing_one_app_keeps_other_apps_pending_activations() {
        let coordinator = AuxiliaryOpenCoordinator::new();
        let clipboard = WindowIdentity {
            app_id: "com.attson.clipboard".to_string(),
            window_id: "history".to_string(),
        };
        let other = WindowIdentity {
            app_id: "com.example.clipboard".to_string(),
            window_id: "history".to_string(),
        };
        let mut pending = coordinator.pending.lock().unwrap();
        pending.insert(
            clipboard.clone(),
            activation("com.attson.clipboard", "history", "clipboard"),
        );
        pending.insert(
            other.clone(),
            activation("com.example.clipboard", "history", "other"),
        );
        drop(pending);

        coordinator.clear_app("com.attson.clipboard").unwrap();

        assert!(coordinator.latest(&clipboard).unwrap().is_none());
        assert_eq!(
            coordinator.latest(&other).unwrap().unwrap().activation_id,
            "other"
        );
    }

    #[tokio::test]
    async fn failed_open_attempt_removes_its_pending_activation() {
        let coordinator = AuxiliaryOpenCoordinator::new();
        let identity = WindowIdentity {
            app_id: "com.attson.clipboard".to_string(),
            window_id: "history".to_string(),
        };
        let attempt = begin(
            &coordinator,
            identity.clone(),
            activation("com.attson.clipboard", "history", "failed"),
        )
        .await
        .unwrap();

        assert_eq!(
            coordinator
                .latest(&identity)
                .unwrap()
                .unwrap()
                .activation_id,
            "failed"
        );
        drop(attempt);
        assert!(coordinator.latest(&identity).unwrap().is_none());
    }

    #[tokio::test]
    async fn same_window_opens_serialize_and_the_latest_activation_wins() {
        let coordinator = AuxiliaryOpenCoordinator::new();
        let identity = WindowIdentity {
            app_id: "com.attson.clipboard".to_string(),
            window_id: "history".to_string(),
        };
        let first = begin(
            &coordinator,
            identity.clone(),
            activation("com.attson.clipboard", "history", "first"),
        )
        .await
        .unwrap();
        let mut second = Box::pin(begin(
            &coordinator,
            identity.clone(),
            activation("com.attson.clipboard", "history", "second"),
        ));

        assert!(matches!(poll!(second.as_mut()), Poll::Pending));
        first.commit();
        let second = timeout(Duration::from_secs(1), second)
            .await
            .expect("second open should continue after the first completes")
            .unwrap();
        second.commit();

        assert_eq!(
            coordinator
                .latest(&identity)
                .unwrap()
                .unwrap()
                .activation_id,
            "second"
        );
    }

    #[tokio::test]
    async fn same_app_overlay_declarations_serialize_in_request_order() {
        let coordinator = AuxiliaryOpenCoordinator::new();
        let first = begin(
            &coordinator,
            WindowIdentity {
                app_id: "com.example.app".into(),
                window_id: "capture-overlay".into(),
            },
            activation("com.example.app", "capture-overlay", "first"),
        )
        .await
        .unwrap();
        let mut next = Box::pin(begin(
            &coordinator,
            WindowIdentity {
                app_id: "com.example.app".into(),
                window_id: "recording-overlay".into(),
            },
            activation("com.example.app", "recording-overlay", "second"),
        ));
        assert!(matches!(poll!(next.as_mut()), Poll::Pending));
        first.commit();
        timeout(Duration::from_secs(1), next)
            .await
            .unwrap()
            .unwrap()
            .commit();
    }

    #[tokio::test]
    async fn different_app_opens_do_not_share_a_global_lock() {
        let coordinator = AuxiliaryOpenCoordinator::new();
        let history = WindowIdentity {
            app_id: "com.attson.clipboard".to_string(),
            window_id: "history".to_string(),
        };
        let preview = WindowIdentity {
            app_id: "com.other.clipboard".to_string(),
            window_id: "preview".to_string(),
        };
        let history_attempt = begin(
            &coordinator,
            history,
            activation("com.attson.clipboard", "history", "history"),
        )
        .await
        .unwrap();

        let preview_attempt = timeout(
            Duration::from_secs(1),
            begin(
                &coordinator,
                preview,
                activation("com.other.clipboard", "preview", "preview"),
            ),
        )
        .await
        .expect("an unrelated window should not wait for the history window")
        .unwrap();

        preview_attempt.commit();
        history_attempt.commit();
    }
}
