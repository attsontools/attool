import { invoke } from '@tauri-apps/api/core';
import { previewDrop, cancelDrop } from './packageDrop';
import { listen } from '@tauri-apps/api/event';

import type {
  CatalogSnapshot,
  DevelopmentPreview,
  InstalledPlugin,
  InspectedPluginPackage,
  PluginApi,
  PluginHistoryRecord,
  NativeServiceStatus,
  PluginOperationSnapshot,
  CatalogInstallResult
} from './types';

export function createPluginApi(): PluginApi {
  return {
    previewDrop,
    cancelDrop,
    developerMode: () => invoke<boolean>('plugin_developer_mode'),
    setDeveloperMode: (enabled) => invoke('plugin_set_developer_mode', { enabled }),
    previewDevelopment: (path) => invoke<DevelopmentPreview>('plugin_preview_development', { path }),
    finishDevelopment: (token, accept) => invoke<InstalledPlugin | null>('plugin_finish_development', { token, accept }),
    stopDevelopment: (appId, uninstall) => invoke('plugin_stop_development', { appId, uninstall }),
    inspectPackage: (path) =>
      invoke<InspectedPluginPackage>('plugin_inspect_package', { path }),
    installPackage: (path) =>
      invoke<InstalledPlugin>('plugin_install_package', { path }),
    listInstalled: () => invoke<InstalledPlugin[]>('plugin_list_installed'),
    listNativeServiceStatuses: () =>
      invoke<NativeServiceStatus[]>('plugin_list_native_service_statuses'),
    listenNativeServiceStatuses: async (listener) =>
      listen<NativeServiceStatus>('plugin://native-service-status', (event) => listener(event.payload)),
    listHistory: () => invoke<PluginHistoryRecord[]>('plugin_list_history'),
    listCatalog: () => invoke<CatalogSnapshot | null>('plugin_catalog_list'),
    refreshCatalog: () => invoke<CatalogSnapshot>('plugin_catalog_refresh'),
    getCatalogDownloadSettings: () =>
      invoke('plugin_get_catalog_download_settings'),
    updateCatalogDownloadSettings: (settings) =>
      invoke('plugin_update_catalog_download_settings', { settings }),
    installCatalogApp: (appId, acceptedPermissions) =>
      invoke<PluginOperationSnapshot>('plugin_install_catalog_app', { appId, acceptedPermissions }),
    updateCatalogApp: (appId, acceptedAddedPermissions) =>
      invoke<PluginOperationSnapshot>('plugin_update_catalog_app', { appId, acceptedAddedPermissions }),
    completeCatalogInstall: (operationId) =>
      invoke<CatalogInstallResult>('plugin_complete_catalog_install', { operationId }),
    failCatalogInstall: (operationId) =>
      invoke<PluginOperationSnapshot>('plugin_fail_catalog_install', { operationId }),
    cancelCatalogInstall: (operationId) =>
      invoke<PluginOperationSnapshot>('plugin_cancel_catalog_install', { operationId }),
    getOperation: (operationId) =>
      invoke<PluginOperationSnapshot>('plugin_get_operation', { operationId }),
    getLatestOperation: () =>
      invoke<PluginOperationSnapshot | null>('plugin_get_latest_operation'),
    getLatestOperations: () =>
      invoke<PluginOperationSnapshot[]>('plugin_get_latest_operations'),
    listenOperations: async (listener) =>
      listen<PluginOperationSnapshot>('plugin://operation-state', (event) => listener(event.payload)),
    confirmPluginLaunch: (appId, version) =>
      invoke<boolean>('plugin_confirm_plugin_launch', { appId, version }),
    rollbackPluginLaunch: (appId, version) =>
      invoke<InstalledPlugin | null>('plugin_rollback_plugin_launch', { appId, version }),
    setEnabled: (appId, enabled) =>
      invoke<void>('plugin_set_enabled', { appId, enabled }),
    uninstall: (appId, deleteData) =>
      invoke<void>('plugin_uninstall', { appId, deleteData })
  };
}
