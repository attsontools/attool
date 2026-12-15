use super::install::InstalledPlugin;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};
use tauri_plugin_global_shortcut::Shortcut;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutError {
    pub code: String,
    pub message: String,
}
fn invalid() -> ShortcutError {
    ShortcutError {
        code: "HOST_SHORTCUT_INVALID".into(),
        message: "Shortcut synchronization is invalid".into(),
    }
}
fn failed() -> ShortcutError {
    ShortcutError {
        code: "HOST_SHORTCUT_REGISTRATION_FAILED".into(),
        message: "Shortcut registration failed".into(),
    }
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SyncEvent {
    #[serde(rename = "type")]
    kind: String,
    entries: Vec<ShortcutEntry>,
}
#[derive(Clone, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ShortcutEntry {
    id: String,
    accelerator: String,
    window_id: String,
    payload: Value,
}
#[derive(Clone)]
struct Target {
    entry: ShortcutEntry,
    shortcut: Shortcut,
}
fn validate(plugin: &InstalledPlugin, event: Value) -> Result<Vec<Target>, ShortcutError> {
    if !plugin.enabled
        || !["host.ui.shortcuts", "host.ui.auxiliary"]
            .iter()
            .all(|p| plugin.permissions.iter().any(|v| v == p))
        || !plugin.native_service.as_ref().is_some_and(|service| {
            service.lifecycle == "background" && service.version == plugin.version
        })
    {
        return Err(invalid());
    }
    if serde_json::to_vec(&event)
        .map(|b| b.len() > 2048)
        .unwrap_or(true)
    {
        return Err(invalid());
    }
    let event: SyncEvent = serde_json::from_value(event).map_err(|_| invalid())?;
    if event.kind != "host.shortcuts.sync" || event.entries.len() > 2 {
        return Err(invalid());
    }
    let mut ids = HashSet::new();
    let mut keys = HashSet::new();
    let mut windows = HashSet::new();
    event
        .entries
        .into_iter()
        .map(|entry| {
            if !super::frame_resource::valid_id(&entry.id)
                || entry.accelerator.len() > 128
                || entry.accelerator.trim() != entry.accelerator
                || !plugin.windows.contains_key(&entry.window_id)
                || super::external_command::system_command(&plugin.app_id, &entry.window_id)
                    .is_none()
                || entry.payload != serde_json::json!({"source":"globalShortcut"})
                || !ids.insert(entry.id.clone())
                || !windows.insert(entry.window_id.clone())
            {
                return Err(invalid());
            }
            let shortcut = entry
                .accelerator
                .parse::<Shortcut>()
                .map_err(|_| invalid())?;
            if !keys.insert(shortcut.id()) {
                return Err(invalid());
            }
            Ok(Target { entry, shortcut })
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ServiceIdentity {
    pub app_id: String,
    pub version: String,
    pub generation: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct CallbackIdentity {
    service: ServiceIdentity,
    revision: u64,
}
trait ShortcutBackend {
    fn register(&mut self, shortcut: Shortcut, callback: &CallbackIdentity) -> Result<(), ()>;
    fn unregister(&mut self, shortcut: Shortcut) -> Result<(), ()>;
    fn is_registered(&self, shortcut: Shortcut) -> bool;
}
#[derive(Default)]
struct ShortcutRegistry {
    apps: HashMap<String, Registration>,
    revoked_generations: HashMap<String, u64>,
    next_revision: u64,
}
struct Registration {
    identity: ServiceIdentity,
    revision: u64,
    targets: Vec<Target>,
    owned: BTreeMap<u32, Shortcut>,
    active: bool,
}
impl Registration {
    fn callback(&self) -> CallbackIdentity {
        CallbackIdentity {
            service: self.identity.clone(),
            revision: self.revision,
        }
    }
}
impl ShortcutRegistry {
    fn sync(
        &mut self,
        identity: ServiceIdentity,
        targets: Vec<Target>,
        backend: &mut impl ShortcutBackend,
    ) -> Result<(), ShortcutError> {
        if identity.generation == 0
            || self
                .revoked_generations
                .get(&identity.app_id)
                .is_some_and(|g| identity.generation <= *g)
            || self.apps.get(&identity.app_id).is_some_and(|r| {
                r.identity.generation > identity.generation
                    || r.identity.generation == identity.generation
                        && r.identity.version != identity.version
            })
        {
            return Err(invalid());
        }
        let mut previous = self
            .apps
            .remove(&identity.app_id)
            .unwrap_or_else(|| Registration {
                identity: identity.clone(),
                revision: 0,
                targets: vec![],
                owned: BTreeMap::new(),
                active: true,
            });
        if !previous.active && !previous.owned.is_empty() {
            self.apps.insert(identity.app_id.clone(), previous);
            self.clear_owned(&identity.app_id, backend, false)?;
            previous = Registration {
                identity: identity.clone(),
                revision: 0,
                targets: vec![],
                owned: BTreeMap::new(),
                active: true,
            };
        }
        if previous.identity == identity
            && previous.active
            && previous
                .targets
                .iter()
                .map(|t| &t.entry)
                .eq(targets.iter().map(|t| &t.entry))
        {
            self.apps.insert(identity.app_id, previous);
            return Ok(());
        }
        let Some(revision) = self.next_revision.checked_add(1) else {
            self.apps.insert(identity.app_id, previous);
            return Err(invalid());
        };
        self.next_revision = revision;
        let callback = CallbackIdentity {
            service: identity.clone(),
            revision,
        };
        let desired: BTreeMap<u32, Shortcut> = targets
            .iter()
            .map(|t| (t.shortcut.id(), t.shortcut))
            .collect();
        let mut added = Vec::new();
        let mut removed = Vec::new();
        let mut installed = previous.owned.clone();
        let result = (|| {
            for (key, shortcut) in &desired {
                if previous.owned.contains_key(key) {
                    continue;
                }
                if backend.is_registered(*shortcut)
                    || backend.register(*shortcut, &callback).is_err()
                {
                    return Err(());
                }
                added.push(*shortcut);
                installed.insert(*key, *shortcut);
            }
            for (key, shortcut) in &previous.owned {
                backend.unregister(*shortcut)?;
                removed.push(*shortcut);
                installed.remove(key);
            }
            for (key, shortcut) in &desired {
                if previous.owned.contains_key(key) {
                    backend.register(*shortcut, &callback)?;
                    added.push(*shortcut);
                    installed.insert(*key, *shortcut);
                }
            }
            Ok(())
        })();
        if result.is_err() {
            let mut rollback_failed = false;
            for shortcut in added {
                if backend.unregister(shortcut).is_ok() {
                    installed.remove(&shortcut.id());
                } else {
                    rollback_failed = true;
                }
            }
            for shortcut in removed {
                if backend.register(shortcut, &previous.callback()).is_ok() {
                    installed.insert(shortcut.id(), shortcut);
                } else {
                    rollback_failed = true;
                }
            }
            if rollback_failed {
                previous.active = false;
                previous.owned = installed;
                self.apps.insert(identity.app_id, previous);
                return Err(ShortcutError {
                    code: "HOST_SHORTCUT_ROLLBACK_FAILED".into(),
                    message: "Shortcut rollback failed; registration is unavailable".into(),
                });
            }
            self.apps.insert(identity.app_id, previous);
            return Err(failed());
        }
        self.apps.insert(
            identity.app_id.clone(),
            Registration {
                identity,
                revision,
                targets,
                owned: desired,
                active: true,
            },
        );
        Ok(())
    }
    fn clear_callback(
        &mut self,
        callback: &CallbackIdentity,
        backend: &mut impl ShortcutBackend,
    ) -> Result<bool, ShortcutError> {
        if !self
            .apps
            .get(&callback.service.app_id)
            .is_some_and(|r| r.callback() == *callback)
        {
            return Ok(false);
        }
        self.clear_identity(&callback.service, backend)
    }
    fn clear_identity(
        &mut self,
        identity: &ServiceIdentity,
        backend: &mut impl ShortcutBackend,
    ) -> Result<bool, ShortcutError> {
        if !self
            .apps
            .get(&identity.app_id)
            .is_some_and(|registration| registration.identity == *identity)
        {
            return Ok(false);
        }
        self.clear(&identity.app_id, backend)?;
        Ok(true)
    }
    fn clear(
        &mut self,
        app_id: &str,
        backend: &mut impl ShortcutBackend,
    ) -> Result<(), ShortcutError> {
        self.clear_owned(app_id, backend, true)
    }
    fn clear_owned(
        &mut self,
        app_id: &str,
        backend: &mut impl ShortcutBackend,
        revoke: bool,
    ) -> Result<(), ShortcutError> {
        let Some(mut registration) = self.apps.remove(app_id) else {
            return Ok(());
        };
        if revoke {
            let generation = self.revoked_generations.entry(app_id.into()).or_default();
            *generation = (*generation).max(registration.identity.generation);
        }
        registration.active = false;
        registration
            .owned
            .retain(|_, shortcut| backend.unregister(*shortcut).is_err());
        if registration.owned.is_empty() {
            Ok(())
        } else {
            self.apps.insert(app_id.into(), registration);
            Err(ShortcutError {
                code: "HOST_SHORTCUT_UNREGISTER_FAILED".into(),
                message: "Shortcut cleanup failed; registration is unavailable".into(),
            })
        }
    }
    fn callback_activation(
        &self,
        callback: &CallbackIdentity,
        key: u32,
    ) -> Option<(ServiceIdentity, String, Value)> {
        let registration = self.apps.get(&callback.service.app_id)?;
        if registration.callback() != *callback {
            return None;
        }
        self.activation(&callback.service.app_id, key)
    }
    fn activation(&self, app_id: &str, key: u32) -> Option<(ServiceIdentity, String, Value)> {
        let registration = self.apps.get(app_id).filter(|value| value.active)?;
        let target = registration
            .targets
            .iter()
            .find(|target| target.shortcut.id() == key)?;
        Some((
            registration.identity.clone(),
            target.entry.window_id.clone(),
            serde_json::json!({"source":"globalShortcut"}),
        ))
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutStatus {
    pub available: bool,
    pub unavailable_reason: Option<String>,
    pub registration_error: Option<String>,
    pub entries: Vec<ShortcutStatusEntry>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutStatusEntry {
    pub id: String,
    pub window_id: String,
    pub system_shortcut_command: Option<String>,
}
fn replace_for_environment(
    registry: &mut ShortcutRegistry,
    identity: ServiceIdentity,
    targets: Vec<Target>,
    backend: &mut impl ShortcutBackend,
    wayland: bool,
) -> Result<ShortcutStatus, ShortcutError> {
    let entries = targets
        .iter()
        .map(|target| ShortcutStatusEntry {
            id: target.entry.id.clone(),
            window_id: target.entry.window_id.clone(),
            system_shortcut_command: if wayland {
                super::external_command::system_command(&identity.app_id, &target.entry.window_id)
            } else {
                None
            },
        })
        .collect();
    if wayland {
        registry.clear(&identity.app_id, backend)?;
    } else {
        registry.sync(identity, targets, backend)?;
    }
    Ok(ShortcutStatus {
        available: !wayland,
        unavailable_reason: wayland
            .then(|| "Global shortcuts are unavailable in this Wayland session".into()),
        registration_error: None,
        entries,
    })
}

#[derive(Clone, Default)]
pub struct ShortcutRuntime {
    registry: Arc<Mutex<ShortcutRegistry>>,
    statuses: Arc<Mutex<HashMap<String, ShortcutStatus>>>,
    closing: Arc<AtomicBool>,
}
struct NativeBackend<'a> {
    app: &'a AppHandle,
    runtime: ShortcutRuntime,
}
impl ShortcutBackend for NativeBackend<'_> {
    fn register(&mut self, shortcut: Shortcut, callback: &CallbackIdentity) -> Result<(), ()> {
        let runtime = self.runtime.clone();
        let callback = callback.clone();
        self.app
            .global_shortcut()
            .on_shortcut(shortcut, move |app, shortcut, event| {
                if event.state() == ShortcutState::Pressed {
                    let runtime = runtime.clone();
                    let app = app.clone();
                    let callback = callback.clone();
                    let key = shortcut.id();
                    tauri::async_runtime::spawn_blocking(move || {
                        runtime.activate(&app, &callback, key)
                    });
                }
            })
            .map_err(|_| ())
    }
    fn unregister(&mut self, shortcut: Shortcut) -> Result<(), ()> {
        self.app
            .global_shortcut()
            .unregister(shortcut)
            .map_err(|_| ())
    }
    fn is_registered(&self, shortcut: Shortcut) -> bool {
        self.app.global_shortcut().is_registered(shortcut)
    }
}
fn is_wayland() -> bool {
    cfg!(target_os = "linux")
        && (std::env::var("XDG_SESSION_TYPE")
            .ok()
            .is_some_and(|s| s.eq_ignore_ascii_case("wayland"))
            || std::env::var("WAYLAND_DISPLAY")
                .ok()
                .is_some_and(|s| !s.trim().is_empty()))
}
fn current_shortcut_plugin(app: &AppHandle, identity: &ServiceIdentity) -> Option<InstalledPlugin> {
    let plugin = app
        .try_state::<super::http_service::NativeServiceRuntime>()?
        .current_plugin(&identity.app_id, &identity.version, identity.generation)
        .ok()?;
    validate(
        &plugin,
        serde_json::json!({"type":"host.shortcuts.sync","entries":[]}),
    )
    .ok()?;
    Some(plugin)
}
impl ShortcutRuntime {
    pub(super) fn sync(
        &self,
        app: &AppHandle,
        app_id: &str,
        version: &str,
        generation: u64,
        event: Value,
    ) {
        if super::development::identity(app_id).is_some() {
            return;
        }
        let identity = ServiceIdentity {
            app_id: app_id.into(),
            version: version.into(),
            generation,
        };
        let Ok(mut registry) = self.registry.lock() else {
            return;
        };
        if self.closing.load(Ordering::Acquire) {
            return;
        }
        let Some(plugin) = current_shortcut_plugin(app, &identity) else {
            self.clear_identity_locked(app, &identity, &mut registry);
            return;
        };
        let targets = match validate(&plugin, event) {
            Ok(targets) => targets,
            Err(error) => {
                self.record_error(app, app_id, error);
                return;
            }
        };
        let mut backend = NativeBackend {
            app,
            runtime: self.clone(),
        };
        let result = replace_for_environment(
            &mut registry,
            identity.clone(),
            targets,
            &mut backend,
            is_wayland(),
        );
        if self.closing.load(Ordering::Acquire) || current_shortcut_plugin(app, &identity).is_none()
        {
            self.clear_identity_locked(app, &identity, &mut registry);
            return;
        }
        match result {
            Ok(status) => {
                if let Ok(mut statuses) = self.statuses.lock() {
                    statuses.insert(app_id.into(), status.clone());
                }
                let _ = app.emit_to(
                    "main",
                    "plugin://shortcuts-state",
                    serde_json::json!({"appId":app_id,"state":status}),
                );
            }
            Err(error) => self.record_error(app, app_id, error),
        }
    }
    fn clear_identity_locked(
        &self,
        app: &AppHandle,
        identity: &ServiceIdentity,
        registry: &mut ShortcutRegistry,
    ) {
        let mut backend = NativeBackend {
            app,
            runtime: self.clone(),
        };
        self.record_clear_result(
            app,
            &identity.app_id,
            registry.clear_identity(identity, &mut backend),
        );
    }
    fn record_clear_result(
        &self,
        app: &AppHandle,
        app_id: &str,
        result: Result<bool, ShortcutError>,
    ) {
        match result {
            Ok(true) => {
                if let Ok(mut statuses) = self.statuses.lock() {
                    statuses.remove(app_id);
                }
            }
            Err(error) => self.record_error(app, app_id, error),
            _ => {}
        }
    }
    fn clear_callback(&self, app: &AppHandle, callback: &CallbackIdentity) {
        if let Ok(mut registry) = self.registry.lock() {
            let mut backend = NativeBackend {
                app,
                runtime: self.clone(),
            };
            self.record_clear_result(
                app,
                &callback.service.app_id,
                registry.clear_callback(callback, &mut backend),
            );
        }
    }
    fn record_error(&self, app: &AppHandle, app_id: &str, error: ShortcutError) {
        if let Ok(mut statuses) = self.statuses.lock() {
            let state = statuses
                .entry(app_id.into())
                .or_insert_with(|| ShortcutStatus {
                    available: !is_wayland(),
                    unavailable_reason: None,
                    registration_error: None,
                    entries: vec![],
                });
            state.registration_error = Some(error.code);
            let _ = app.emit_to(
                "main",
                "plugin://shortcuts-state",
                serde_json::json!({"appId":app_id,"state":state}),
            );
        }
    }
    fn activate(&self, app: &AppHandle, callback: &CallbackIdentity, key: u32) {
        if self.closing.load(Ordering::Acquire) {
            return;
        }
        let activation = self
            .registry
            .lock()
            .ok()
            .and_then(|registry| registry.callback_activation(callback, key));
        let Some((identity, window_id, _)) = activation else {
            return;
        };
        let Some(plugin) = current_shortcut_plugin(app, &identity) else {
            self.clear_callback(app, callback);
            return;
        };
        if !plugin.windows.contains_key(&window_id) {
            self.clear_callback(app, callback);
            return;
        }
        if let Some(auxiliary) = app.try_state::<super::auxiliary_window::AuxiliaryWindowRuntime>()
        {
            auxiliary.route_shortcut_activation(
                app,
                &identity.app_id,
                &identity.version,
                identity.generation,
                &window_id,
            );
        }
    }
    pub(super) fn clear_app(&self, app: &AppHandle, app_id: &str) {
        let mut backend = NativeBackend {
            app,
            runtime: self.clone(),
        };
        let Ok(mut registry) = self.registry.lock() else {
            return;
        };
        let result = registry.clear(app_id, &mut backend);
        if let Ok(mut statuses) = self.statuses.lock() {
            statuses.remove(app_id);
        }
        if let Err(error) = result {
            self.record_error(app, app_id, error);
        }
    }
    pub(super) fn clear_all(&self, app: &AppHandle) {
        self.closing.store(true, Ordering::Release);
        let ids = self
            .registry
            .lock()
            .map(|registry| registry.apps.keys().cloned().collect::<Vec<_>>())
            .unwrap_or_default();
        for app_id in ids {
            self.clear_app(app, &app_id);
        }
        if let Ok(mut statuses) = self.statuses.lock() {
            statuses.clear();
        }
    }
    fn status(&self, app_id: &str) -> ShortcutStatus {
        self.statuses
            .lock()
            .ok()
            .and_then(|states| states.get(app_id).cloned())
            .unwrap_or_else(|| ShortcutStatus {
                available: !is_wayland(),
                unavailable_reason: is_wayland()
                    .then(|| "Global shortcuts are unavailable in this Wayland session".into()),
                registration_error: None,
                entries: vec![],
            })
    }
}

#[tauri::command]
pub async fn plugin_shortcut_state(
    app_id: String,
    session_id: String,
    window: WebviewWindow,
    runtime: State<'_, ShortcutRuntime>,
    auxiliary: State<'_, super::auxiliary_window::AuxiliaryWindowRuntime>,
    native_services: State<'_, super::http_service::NativeServiceRuntime>,
) -> Result<ShortcutStatus, ShortcutError> {
    auxiliary
        .authorize_frame_app(&session_id, window.label(), &app_id)
        .map_err(|_| invalid())?;
    let (version, generation) = native_services.live_identity(&app_id).ok_or_else(invalid)?;
    let plugin = native_services
        .current_plugin(&app_id, &version, generation)
        .map_err(|_| invalid())?;
    validate(
        &plugin,
        serde_json::json!({"type":"host.shortcuts.sync","entries":[]}),
    )?;
    if super::development::identity(&app_id).is_some() {
        return Ok(ShortcutStatus {
            available: false,
            unavailable_reason: None,
            registration_error: None,
            entries: vec![],
        });
    }
    Ok(runtime.status(&app_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[derive(Default)]
    struct Platform {
        installed: HashSet<u32>,
        fail_register: HashSet<u32>,
        fail_register_once: HashSet<u32>,
        fail_unregister: HashSet<u32>,
        callbacks: HashMap<u32, CallbackIdentity>,
    }
    impl ShortcutBackend for Platform {
        fn register(&mut self, s: Shortcut, callback: &CallbackIdentity) -> Result<(), ()> {
            if self.fail_register.contains(&s.id())
                || self.fail_register_once.remove(&s.id())
                || !self.installed.insert(s.id())
            {
                Err(())
            } else {
                self.callbacks.insert(s.id(), callback.clone());
                Ok(())
            }
        }
        fn unregister(&mut self, s: Shortcut) -> Result<(), ()> {
            if self.fail_unregister.contains(&s.id()) {
                Err(())
            } else {
                self.installed.remove(&s.id());
                self.callbacks.remove(&s.id());
                Ok(())
            }
        }
        fn is_registered(&self, s: Shortcut) -> bool {
            self.installed.contains(&s.id())
        }
    }
    fn plugin() -> InstalledPlugin {
        InstalledPlugin {
            app_id:"com.attson.image".into(), name:"Image".into(), version:"1.0.0".into(), publisher_id:"attson".into(), publisher_name:"Attson".into(), publisher_key_id:"test".into(), entry:"ui/index.html".into(),
            windows:serde_json::from_value(json!({"capture-overlay":{"entry":"ui/capture.html","presentation":"fullscreenOverlay","instancePolicy":"single"},"recording-overlay":{"entry":"ui/record.html","presentation":"fullscreenOverlay","instancePolicy":"single"}})).unwrap(),
            permissions:vec!["host.ui.shortcuts".into(),"host.ui.auxiliary".into()], enabled:true, installed_at:"2026-01-01".into(),
            native_service:Some(serde_json::from_value(json!({"entry":"native/service","version":"1.0.0","sha256":"a".repeat(64),"protocolVersion":1,"lifecycle":"background"})).unwrap()),
            root:Default::default(),files:Default::default(),
        }
    }
    fn event(a: &str, b: &str) -> Value {
        json!({"type":"host.shortcuts.sync","entries":[{"id":"capture","accelerator":a,"windowId":"capture-overlay","payload":{"source":"globalShortcut"}},{"id":"recording","accelerator":b,"windowId":"recording-overlay","payload":{"source":"globalShortcut"}}]})
    }
    fn identity(app: &str, generation: u64) -> ServiceIdentity {
        ServiceIdentity {
            app_id: app.into(),
            version: "1.0.0".into(),
            generation,
        }
    }
    fn key(value: &str) -> u32 {
        value.parse::<Shortcut>().unwrap().id()
    }
    #[test]
    fn delayed_callbacks_cannot_activate_a_reconnected_registration() {
        let mut registry = ShortcutRegistry::default();
        let mut platform = Platform::default();
        let p = plugin();
        registry
            .sync(
                identity(&p.app_id, 1),
                validate(&p, event("Alt+Shift+A", "Alt+Shift+R")).unwrap(),
                &mut platform,
            )
            .unwrap();
        let delayed_key = key("Alt+Shift+A");
        let delayed_callback = platform.callbacks[&delayed_key].clone();
        registry
            .sync(
                identity(&p.app_id, 2),
                validate(&p, event("Alt+Shift+A", "Alt+Shift+R")).unwrap(),
                &mut platform,
            )
            .unwrap();
        assert!(
            registry
                .callback_activation(&delayed_callback, delayed_key)
                .is_none(),
            "a queued old callback must not adopt a new service generation"
        );
        assert!(registry
            .callback_activation(&platform.callbacks[&delayed_key], delayed_key)
            .is_some());
        let before_revision = platform.callbacks[&delayed_key].clone();
        let mut changed = event("Alt+Shift+A", "Alt+Shift+R");
        changed["entries"][0]["id"] = json!("capture-revised");
        registry
            .sync(
                identity(&p.app_id, 2),
                validate(&p, changed).unwrap(),
                &mut platform,
            )
            .unwrap();
        assert!(
            registry
                .callback_activation(&before_revision, delayed_key)
                .is_none(),
            "same-generation replacements must invalidate old callbacks"
        );
        assert!(registry
            .callback_activation(&platform.callbacks[&delayed_key], delayed_key)
            .is_some());
    }

    #[test]
    fn delayed_callback_cleanup_cannot_clear_a_new_revision_in_the_same_connection() {
        let mut registry = ShortcutRegistry::default();
        let mut platform = Platform::default();
        let p = plugin();
        registry
            .sync(
                identity(&p.app_id, 1),
                validate(&p, event("Alt+Shift+A", "Alt+Shift+R")).unwrap(),
                &mut platform,
            )
            .unwrap();
        let capture = key("Alt+Shift+A");
        let stale = platform.callbacks[&capture].clone();
        let mut changed = event("Alt+Shift+A", "Alt+Shift+R");
        changed["entries"][0]["id"] = json!("capture-revised");
        registry
            .sync(
                identity(&p.app_id, 1),
                validate(&p, changed).unwrap(),
                &mut platform,
            )
            .unwrap();
        assert!(!registry.clear_callback(&stale, &mut platform).unwrap());
        assert!(registry
            .callback_activation(&platform.callbacks[&capture], capture)
            .is_some());
    }

    #[test]
    fn a_failed_callback_rebind_restores_the_previous_registration_identity() {
        let mut registry = ShortcutRegistry::default();
        let mut platform = Platform::default();
        let p = plugin();
        registry
            .sync(
                identity(&p.app_id, 1),
                validate(&p, event("Alt+Shift+A", "Alt+Shift+R")).unwrap(),
                &mut platform,
            )
            .unwrap();
        let capture = key("Alt+Shift+A");
        let original = platform.callbacks[&capture].clone();
        platform.fail_register_once.insert(capture);
        assert!(registry
            .sync(
                identity(&p.app_id, 2),
                validate(&p, event("Alt+Shift+A", "Alt+Shift+R")).unwrap(),
                &mut platform
            )
            .is_err());
        assert_eq!(
            platform.installed,
            HashSet::from([capture, key("Alt+Shift+R")])
        );
        assert_eq!(platform.callbacks[&capture], original);
        assert!(registry.callback_activation(&original, capture).is_some());
        registry
            .sync(
                identity(&p.app_id, 2),
                validate(&p, event("Alt+Shift+A", "Alt+Shift+R")).unwrap(),
                &mut platform,
            )
            .unwrap();
        assert!(registry.callback_activation(&original, capture).is_none());
        assert!(registry
            .callback_activation(&platform.callbacks[&capture], capture)
            .is_some());
    }

    #[test]
    fn strict_sync_requires_permission_background_identity_declared_distinct_targets_and_fixed_payloads(
    ) {
        assert_eq!(
            validate(&plugin(), event("Alt+Shift+A", "Alt+Shift+R"))
                .unwrap()
                .len(),
            2
        );
        let mut cases = vec![
            event("Alt+Shift+A", "Alt+Shift+A"),
            event("garbage", "Alt+Shift+R"),
            event("Shift", "Alt+Shift+R"),
            event("Ctrl+Shift+A", "Control+Shift+A"),
        ];
        let mut extra = event("Alt+Shift+A", "Alt+Shift+R");
        extra["path"] = json!("/private");
        cases.push(extra);
        for (field, value) in [
            ("windowId", json!("missing")),
            (
                "payload",
                json!({"source":"globalShortcut","mode":"capture"}),
            ),
            ("accelerator", json!("a".repeat(129))),
            ("id", json!("../id")),
            ("path", json!("/private")),
        ] {
            let mut bad = event("Alt+Shift+A", "Alt+Shift+R");
            bad["entries"][0][field] = value;
            cases.push(bad);
        }
        let mut duplicate = event("Alt+Shift+A", "Alt+Shift+R");
        duplicate["entries"][1]["windowId"] = json!("capture-overlay");
        cases.push(duplicate);
        let mut many = event("Alt+Shift+A", "Alt+Shift+R");
        let third = many["entries"][0].clone();
        many["entries"].as_array_mut().unwrap().push(third);
        cases.push(many);
        for bad in cases {
            assert!(validate(&plugin(), bad).is_err());
        }
        for mode in 0..4 {
            let mut p = plugin();
            match mode {
                0 => p.enabled = false,
                1 => p.permissions.clear(),
                2 => p.native_service.as_mut().unwrap().lifecycle = "onDemand".into(),
                _ => p.native_service = None,
            };
            assert!(validate(&p, event("Alt+Shift+A", "Alt+Shift+R")).is_err());
        }
    }
    #[test]
    fn registration_is_atomic_on_conflicts_and_activates_exact_fixed_payload() {
        let mut registry = ShortcutRegistry::default();
        let mut platform = Platform::default();
        let p = plugin();
        registry
            .sync(
                identity(&p.app_id, 1),
                validate(&p, event("Alt+Shift+A", "Alt+Shift+R")).unwrap(),
                &mut platform,
            )
            .unwrap();
        assert_eq!(
            registry.activation(&p.app_id, key("Alt+Shift+A")),
            Some((
                identity(&p.app_id, 1),
                "capture-overlay".into(),
                json!({"source":"globalShortcut"})
            ))
        );
        platform.fail_register.insert(key("Alt+Shift+T"));
        assert!(registry
            .sync(
                identity(&p.app_id, 1),
                validate(&p, event("Alt+Shift+C", "Alt+Shift+T")).unwrap(),
                &mut platform
            )
            .is_err());
        assert_eq!(
            platform.installed,
            HashSet::from([key("Alt+Shift+A"), key("Alt+Shift+R")])
        );
        assert!(registry.activation(&p.app_id, key("Alt+Shift+A")).is_some());
        assert!(registry.activation(&p.app_id, key("Alt+Shift+C")).is_none());
        platform.fail_register.clear();
        platform.installed.insert(key("Alt+Shift+T"));
        assert!(registry
            .sync(
                identity(&p.app_id, 1),
                validate(&p, event("Alt+Shift+C", "Alt+Shift+T")).unwrap(),
                &mut platform
            )
            .is_err());
        assert!(registry.activation(&p.app_id, key("Alt+Shift+A")).is_some());
    }
    #[test]
    fn cleanup_and_replacement_are_app_scoped_and_rebind_generations() {
        let mut registry = ShortcutRegistry::default();
        let mut platform = Platform::default();
        let p = plugin();
        registry
            .sync(
                identity(&p.app_id, 1),
                validate(&p, event("Alt+Shift+A", "Alt+Shift+R")).unwrap(),
                &mut platform,
            )
            .unwrap();
        registry
            .sync(
                identity("com.attson.other", 2),
                validate(&p, event("Alt+Shift+C", "Alt+Shift+T")).unwrap(),
                &mut platform,
            )
            .unwrap();
        registry
            .sync(
                identity(&p.app_id, 3),
                validate(&p, event("Alt+Shift+A", "Alt+Shift+R")).unwrap(),
                &mut platform,
            )
            .unwrap();
        assert_eq!(
            registry
                .activation(&p.app_id, key("Alt+Shift+A"))
                .unwrap()
                .0
                .generation,
            3
        );
        registry.clear(&p.app_id, &mut platform).unwrap();
        assert_eq!(
            platform.installed,
            HashSet::from([key("Alt+Shift+C"), key("Alt+Shift+T")])
        );
        assert!(registry.activation(&p.app_id, key("Alt+Shift+A")).is_none());
    }
    #[test]
    fn unregister_failure_rolls_back_and_cleanup_failure_disables_activations_for_retry() {
        let mut registry = ShortcutRegistry::default();
        let mut platform = Platform::default();
        let p = plugin();
        registry
            .sync(
                identity(&p.app_id, 1),
                validate(&p, event("Alt+Shift+A", "Alt+Shift+R")).unwrap(),
                &mut platform,
            )
            .unwrap();
        platform.fail_unregister.insert(key("Alt+Shift+R"));
        assert!(registry
            .sync(
                identity(&p.app_id, 1),
                validate(&p, event("Alt+Shift+C", "Alt+Shift+T")).unwrap(),
                &mut platform
            )
            .is_err());
        assert_eq!(
            platform.installed,
            HashSet::from([key("Alt+Shift+A"), key("Alt+Shift+R")])
        );
        assert!(registry.clear(&p.app_id, &mut platform).is_err());
        assert!(registry.activation(&p.app_id, key("Alt+Shift+R")).is_none());
        platform.fail_unregister.clear();
        registry.clear(&p.app_id, &mut platform).unwrap();
        assert!(platform.installed.is_empty());
    }
    #[test]
    fn wayland_unregisters_only_this_app_and_returns_declared_path_free_commands() {
        let mut registry = ShortcutRegistry::default();
        let mut platform = Platform::default();
        let p = plugin();
        registry
            .sync(
                identity(&p.app_id, 1),
                validate(&p, event("Alt+Shift+A", "Alt+Shift+R")).unwrap(),
                &mut platform,
            )
            .unwrap();
        registry
            .sync(
                identity("com.attson.other", 2),
                validate(&p, event("Alt+Shift+C", "Alt+Shift+T")).unwrap(),
                &mut platform,
            )
            .unwrap();
        let status = replace_for_environment(
            &mut registry,
            identity(&p.app_id, 1),
            validate(&p, event("Alt+Shift+A", "Alt+Shift+R")).unwrap(),
            &mut platform,
            true,
        )
        .unwrap();
        assert!(!status.available);
        assert_eq!(
            status.unavailable_reason.as_deref(),
            Some("Global shortcuts are unavailable in this Wayland session")
        );
        assert_eq!(
            status.entries[0].system_shortcut_command.as_deref(),
            Some("attool --plugin-window com.attson.image/capture-overlay")
        );
        assert_eq!(
            platform.installed,
            HashSet::from([key("Alt+Shift+C"), key("Alt+Shift+T")])
        );
        assert!(!serde_json::to_string(&status).unwrap().contains("/Users/"));
    }

    #[test]
    fn delayed_generations_cannot_replace_or_revive_cleared_registrations() {
        let mut registry = ShortcutRegistry::default();
        let mut platform = Platform::default();
        let p = plugin();
        registry
            .sync(
                identity(&p.app_id, 3),
                validate(&p, event("Alt+Shift+A", "Alt+Shift+R")).unwrap(),
                &mut platform,
            )
            .unwrap();
        assert!(registry
            .sync(
                identity(&p.app_id, 1),
                validate(&p, event("Alt+Shift+C", "Alt+Shift+T")).unwrap(),
                &mut platform
            )
            .is_err());
        assert_eq!(
            registry
                .activation(&p.app_id, key("Alt+Shift+A"))
                .unwrap()
                .0
                .generation,
            3
        );
        registry.clear(&p.app_id, &mut platform).unwrap();
        assert!(registry
            .sync(
                identity(&p.app_id, 3),
                validate(&p, event("Alt+Shift+C", "Alt+Shift+T")).unwrap(),
                &mut platform
            )
            .is_err());
        assert!(platform.installed.is_empty());
        registry
            .sync(
                identity(&p.app_id, 4),
                validate(&p, event("Alt+Shift+C", "Alt+Shift+T")).unwrap(),
                &mut platform,
            )
            .unwrap();
    }

    #[test]
    fn delayed_activation_cleanup_cannot_unregister_a_newer_connection() {
        let mut registry = ShortcutRegistry::default();
        let mut platform = Platform::default();
        let p = plugin();
        registry
            .sync(
                identity(&p.app_id, 3),
                validate(&p, event("Alt+Shift+A", "Alt+Shift+R")).unwrap(),
                &mut platform,
            )
            .unwrap();
        assert!(!registry
            .clear_identity(&identity(&p.app_id, 1), &mut platform)
            .unwrap());
        assert_eq!(
            platform.installed,
            HashSet::from([key("Alt+Shift+A"), key("Alt+Shift+R")])
        );
    }

    #[test]
    fn failed_native_rollback_disables_all_activation_and_retains_only_own_cleanup_handles() {
        let mut registry = ShortcutRegistry::default();
        let mut platform = Platform::default();
        let p = plugin();
        registry
            .sync(
                identity(&p.app_id, 1),
                validate(&p, event("Alt+Shift+A", "Alt+Shift+R")).unwrap(),
                &mut platform,
            )
            .unwrap();
        platform.fail_register.insert(key("Alt+Shift+T"));
        platform.fail_unregister.insert(key("Alt+Shift+C"));
        let error = registry
            .sync(
                identity(&p.app_id, 1),
                validate(&p, event("Alt+Shift+C", "Alt+Shift+T")).unwrap(),
                &mut platform,
            )
            .unwrap_err();
        assert_eq!(error.code, "HOST_SHORTCUT_ROLLBACK_FAILED");
        assert!(registry.activation(&p.app_id, key("Alt+Shift+A")).is_none());
        assert!(registry.activation(&p.app_id, key("Alt+Shift+C")).is_none());
        platform.installed.insert(key("Alt+Shift+X"));
        platform.fail_register.clear();
        platform.fail_unregister.clear();
        registry.clear(&p.app_id, &mut platform).unwrap();
        assert_eq!(platform.installed, HashSet::from([key("Alt+Shift+X")]));
    }
}
