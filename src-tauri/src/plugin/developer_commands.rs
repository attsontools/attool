use super::*;
use crate::plugin::development::{identity, manifest_id, DevelopmentBuild};
use std::path::Path;

#[derive(Default)]
pub(super) struct DevelopmentState {
    pending: Mutex<Option<(String, DevelopmentBuild)>>,
    operations: tokio::sync::Mutex<()>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DevelopmentPreview {
    pub(crate) token: String,
    digest: String,
    package: InspectedPackage,
}

fn unavailable() -> PluginCommandError {
    PluginCommandError::new("DEVELOPMENT_UNAVAILABLE", "开发者模式已关闭或确认已失效")
}

impl PluginRuntime {
    pub(super) fn development_store(&self) -> Result<PluginStore, PluginCommandError> {
        Ok(self.store.lock().map_err(|_| unavailable())?.clone())
    }

    pub(crate) fn preview_development(
        &self,
        path: &Path,
    ) -> Result<DevelopmentPreview, PluginCommandError> {
        let build = self
            .development_store()?
            .stage_development(path, &self.development_keys)?;
        let preview = DevelopmentPreview {
            token: Uuid::new_v4().to_string(),
            digest: build.digest.clone(),
            package: build.package.clone(),
        };
        *self.development.pending.lock().map_err(|_| unavailable())? =
            Some((preview.token.clone(), build));
        Ok(preview)
    }

    pub(crate) fn take_development(
        &self,
        token: &str,
    ) -> Result<DevelopmentBuild, PluginCommandError> {
        let mut pending = self.development.pending.lock().map_err(|_| unavailable())?;
        if !pending.as_ref().is_some_and(|(t, _)| t == token) {
            return Err(unavailable());
        }
        Ok(pending.take().unwrap().1)
    }
}

pub(super) fn main_window(window: &tauri::WebviewWindow) -> Result<(), PluginCommandError> {
    if window.label() != "main" {
        return Err(unavailable());
    }
    Ok(())
}

impl PluginRuntime {
    pub(crate) async fn development_guard(
        &self,
        key: &str,
    ) -> Option<tokio::sync::MutexGuard<'_, ()>> {
        if identity(key).is_some() {
            Some(self.development.operations.lock().await)
        } else {
            None
        }
    }
}

async fn stop(app: &AppHandle, plugin: &InstalledPlugin) -> Result<(), PluginCommandError> {
    if identity(&plugin.app_id).is_none() {
        return Err(unavailable());
    }
    if plugin.native_service.is_some() {
        app.state::<NativeServiceRuntime>()
            .disconnect_for_replacement(&plugin.app_id)
            .await?;
    }
    app.state::<AuxiliaryWindowRuntime>()
        .close_for_app(app, &plugin.app_id)?;
    Ok(())
}

#[tauri::command]
pub fn plugin_developer_mode(
    runtime: State<'_, PluginRuntime>,
) -> Result<bool, PluginCommandError> {
    Ok(runtime.development_store()?.developer_mode()?)
}

#[tauri::command]
pub async fn plugin_set_developer_mode(
    enabled: bool,
    window: tauri::WebviewWindow,
    app: AppHandle,
    runtime: State<'_, PluginRuntime>,
) -> Result<(), PluginCommandError> {
    main_window(&window)?;
    let _guard = runtime.development.operations.lock().await;
    let store = runtime.development_store()?;
    if !enabled {
        runtime
            .development
            .pending
            .lock()
            .map_err(|_| unavailable())?
            .take();
        for plugin in store
            .list()?
            .iter()
            .filter(|p| identity(&p.app_id).is_some())
        {
            stop(&app, plugin).await?;
        }
    }
    Ok(store.set_developer_mode(enabled)?)
}

#[tauri::command]
pub async fn plugin_preview_development(
    path: String,
    window: tauri::WebviewWindow,
    runtime: State<'_, PluginRuntime>,
) -> Result<DevelopmentPreview, PluginCommandError> {
    main_window(&window)?;
    let _guard = runtime.development.operations.lock().await;
    let worker = runtime.inner().clone();
    tauri::async_runtime::spawn_blocking(move || worker.preview_development(Path::new(&path)))
        .await
        .map_err(join_error)?
}

#[tauri::command]
pub async fn plugin_finish_development(
    token: String,
    accept: bool,
    window: tauri::WebviewWindow,
    app: AppHandle,
    runtime: State<'_, PluginRuntime>,
) -> Result<Option<InstalledPlugin>, PluginCommandError> {
    main_window(&window)?;
    let _guard = runtime.development.operations.lock().await;
    let prepared = runtime.take_development(&token)?;
    if !accept {
        return Ok(None);
    }
    let store = runtime.development_store()?;
    let current = store.list()?.into_iter().find(|p| {
        identity(&p.app_id).is_some() && manifest_id(&p.app_id) == prepared.package.app_id
    });
    if let Some(current) = current {
        stop(&app, &current).await?;
    }
    let installed =
        tauri::async_runtime::spawn_blocking(move || store.activate_development(prepared))
            .await
            .map_err(join_error)??;
    Ok(Some(installed))
}

#[tauri::command]
pub async fn plugin_stop_development(
    app_id: String,
    uninstall: bool,
    window: tauri::WebviewWindow,
    app: AppHandle,
    runtime: State<'_, PluginRuntime>,
) -> Result<(), PluginCommandError> {
    main_window(&window)?;
    let _guard = runtime.development.operations.lock().await;
    let store = runtime.development_store()?;
    let plugin = store
        .list()?
        .into_iter()
        .find(|p| p.app_id == app_id)
        .ok_or_else(unavailable)?;
    stop(&app, &plugin).await?;
    if uninstall {
        store.uninstall_development(&app_id)?;
    }
    Ok(())
}
