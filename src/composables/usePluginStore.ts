import { computed, ref } from 'vue';

import { createPluginApi } from '../components/plugins/pluginApi';
import { mergeCatalogApps } from '../components/plugins/catalogMerge';
import { applicationDisplayName } from '../components/plugins/applicationDisplayName';
import type {
  CatalogDownloadSettings,
  CatalogSnapshot,
  InstalledPlugin,
  InspectedPluginPackage,
  NativeServiceStatus,
  PluginApi,
  PluginCommandError,
  PluginHistoryRecord,
  PluginOperationSnapshot
} from '../components/plugins/types';
import type { Tool, ToolGroup, ToolIconId } from '../types/tool';

const catalogToolGroups: Record<string, ToolGroup> = {
  'com.attson.aria2': 'download',
  'com.attson.video': 'download',
  'com.attson.text': 'edit',
  'com.attson.image': 'edit',
  'com.attson.template': 'edit',
  'com.attson.http': 'network',
  'com.attson.network': 'network',
  'com.attson.codec': 'utility',
  'com.attson.generator': 'utility',
  'com.attson.time': 'utility',
  'com.attson.json': 'utility',
  'com.attson.clipboard': 'utility'
};

export function catalogToolGroup(appId: string): ToolGroup {
  return catalogToolGroups[appId] ?? 'utility';
}

function catalogToolIcon(icon: string | undefined): ToolIconId {
  const icons: Record<string, ToolIconId> = {
    codec: 'hash',
    type: 'type',
    dice: 'dice',
    clock: 'clock',
    code: 'code',
    http: 'send',
    clipboard: 'clipboard',
    video: 'video',
    image: 'image',
    wifi: 'wifi',
    chat: 'chat',
    layout: 'layout'
  };
  return icon ? icons[icon] ?? 'apps' : 'apps';
}

function commandError(error: unknown): PluginCommandError {
  if (typeof error === 'object' && error !== null) {
    const value = error as Partial<PluginCommandError>;
    if (typeof value.code === 'string' && typeof value.message === 'string') {
      return {
        code: value.code,
        message: value.message,
        correlationId: value.correlationId ?? ''
      };
    }
  }
  return {
    code: 'PLUGIN_UNKNOWN_ERROR',
    message: String(error),
    correlationId: ''
  };
}

export function usePluginStore(api: PluginApi = createPluginApi()) {
  const apps = ref<InstalledPlugin[]>([]);
  const preview = ref<InspectedPluginPackage | null>(null);
  const history = ref<PluginHistoryRecord[]>([]);
  const nativeServiceStatuses = ref<Map<string, NativeServiceStatus>>(new Map());
  const catalog = ref<CatalogSnapshot | null>(null);
  const catalogDownloadSettings = ref<CatalogDownloadSettings>({
    mode: 'auto',
    acceleratorUrl: 'https://gh-proxy.com'
  });
  const catalogDownloadSettingsLoading = ref(false);
  const loading = ref(false);
  const catalogLoading = ref(false);
  const catalogRefreshing = ref(false);
  const busyAppIds = ref<Set<string>>(new Set());
  const error = ref<PluginCommandError | null>(null);
  const catalogError = ref<PluginCommandError | null>(null);
  const operation = ref<PluginOperationSnapshot | null>(null);
  const operationsByApp = ref<Map<string, PluginOperationSnapshot>>(new Map());
  const activeOperationAppIds = ref<Set<string>>(new Set());
  let operationUnlisten: (() => void) | null = null;
  let nativeServiceStatusUnlisten: (() => void) | null = null;

  function applyOperation(next: PluginOperationSnapshot) {
    const operations = new Map(operationsByApp.value);
    operations.set(next.appId, next);
    operationsByApp.value = operations;
    const activeAppIds = new Set(activeOperationAppIds.value);
    if (next.stage === 'complete' || next.stage === 'rolled-back' || next.stage === 'error') {
      activeAppIds.delete(next.appId);
    } else {
      activeAppIds.add(next.appId);
    }
    activeOperationAppIds.value = activeAppIds;
    operation.value = next;
  }

  function operationForApp(appId: string) {
    return operationsByApp.value.get(appId) ?? null;
  }

  function operationIsActive(appId: string) {
    return activeOperationAppIds.value.has(appId);
  }

  function applyNativeServiceStatus(status: NativeServiceStatus) {
    const current = nativeServiceStatuses.value.get(status.appId);
    if (current && current.updatedAt > status.updatedAt) return;
    const next = new Map(nativeServiceStatuses.value);
    next.set(status.appId, status);
    nativeServiceStatuses.value = next;
  }

  const navigationTools = computed<Tool[]>(() =>
    apps.value
      .filter((app) => app.enabled)
      .map((app) => {
        const serviceStatus = nativeServiceStatuses.value.get(app.appId);
        const catalogIcon = catalog.value?.apps.find((item) => item.appId === app.appId)?.icon;
        return {
          id: `plugin:${app.appId}`,
          name: applicationDisplayName(app),
          description: serviceStatus?.state === 'unavailable'
            ? `后台服务不可用 · ${serviceStatus.errorCode ?? 'NATIVE_SERVICE_UNAVAILABLE'}`
            : `${app.publisherName} 提供的独立应用`,
          status: 'ready',
          icon: catalogToolIcon(catalogIcon),
          group: catalogToolGroup(app.appId),
          source: 'plugin',
          pluginAppId: app.appId
        } as Tool;
      })
  );
  const catalogApps = computed(() =>
    catalog.value ? mergeCatalogApps(catalog.value, apps.value) : []
  );

  async function refreshHistory() {
    try {
      history.value = await api.listHistory();
    } catch (reason) {
      error.value = commandError(reason);
    }
  }

  async function load() {
    loading.value = true;
    error.value = null;
    try {
      if (!operationUnlisten) {
        try {
          operationUnlisten = await api.listenOperations((next) => {
            applyOperation(next);
            if (next.stage === 'complete' || next.stage === 'rolled-back' || next.stage === 'error') {
              void refreshHistory();
            }
          });
        } catch (reason) {
          error.value = commandError(reason);
        }
      }
      if (!nativeServiceStatusUnlisten) {
        try {
          nativeServiceStatusUnlisten = await api.listenNativeServiceStatuses(
            applyNativeServiceStatus
          );
        } catch (reason) {
          error.value = commandError(reason);
        }
      }
      apps.value = await api.listInstalled();
      for (const status of await api.listNativeServiceStatuses()) {
        applyNativeServiceStatus(status);
      }
      await refreshHistory();
      try {
        const restored = await api.getLatestOperations();
        const restoredByApp = new Map(restored.map((next) => [next.appId, next]));
        for (const [appId, current] of operationsByApp.value) {
          restoredByApp.set(appId, current);
        }
        operationsByApp.value = restoredByApp;
        operation.value ??= restored.at(-1) ?? null;
      } catch (reason) {
        error.value = commandError(reason);
      }
      catalogLoading.value = true;
      try {
        catalog.value = await api.listCatalog();
        catalogError.value = null;
      } catch (reason) {
        catalogError.value = commandError(reason);
      } finally {
        catalogLoading.value = false;
      }
      catalogDownloadSettingsLoading.value = true;
      try {
        catalogDownloadSettings.value = await api.getCatalogDownloadSettings();
      } catch (reason) {
        catalogError.value = commandError(reason);
      } finally {
        catalogDownloadSettingsLoading.value = false;
      }
    } catch (reason) {
      error.value = commandError(reason);
    } finally {
      loading.value = false;
    }
  }

  async function refreshCatalog() {
    catalogRefreshing.value = true;
    catalogError.value = null;
    try {
      const refreshed = await api.refreshCatalog();
      catalog.value = refreshed;
      return refreshed;
    } catch (reason) {
      catalogError.value = commandError(reason);
      throw reason;
    } finally {
      catalogRefreshing.value = false;
    }
  }

  async function updateCatalogDownloadSettings(settings: CatalogDownloadSettings) {
    catalogDownloadSettingsLoading.value = true;
    catalogError.value = null;
    try {
      const updated = await api.updateCatalogDownloadSettings(settings);
      catalogDownloadSettings.value = updated;
      return updated;
    } catch (reason) {
      catalogError.value = commandError(reason);
      throw reason;
    } finally {
      catalogDownloadSettingsLoading.value = false;
    }
  }

  async function inspect(path: string) {
    error.value = null;
    try {
      preview.value = await api.inspectPackage(path);
      return preview.value;
    } catch (reason) {
      error.value = commandError(reason);
      throw reason;
    }
  }

  async function install(path: string) {
    error.value = null;
    try {
      const installed = await api.installPackage(path);
      apps.value = [...apps.value.filter((app) => app.appId !== installed.appId), installed];
      preview.value = null;
      await refreshHistory();
      return installed;
    } catch (reason) {
      error.value = commandError(reason);
      throw reason;
    }
  }

  async function installCatalog(appId: string, acceptedPermissions: string[]) {
    busyAppIds.value = new Set(busyAppIds.value).add(appId);
    error.value = null;
    try {
      const next = await api.installCatalogApp(appId, acceptedPermissions);
      applyOperation(next);
      return next;
    } catch (reason) {
      const operationError = commandError(reason);
      await refreshHistory();
      error.value = operationError;
      throw reason;
    } finally {
      const next = new Set(busyAppIds.value);
      next.delete(appId);
      busyAppIds.value = next;
    }
  }

  async function updateCatalog(appId: string, acceptedAddedPermissions: string[]) {
    busyAppIds.value = new Set(busyAppIds.value).add(appId);
    error.value = null;
    try {
      const next = await api.updateCatalogApp(appId, acceptedAddedPermissions);
      applyOperation(next);
      return next;
    } catch (reason) {
      const operationError = commandError(reason);
      await refreshHistory();
      error.value = operationError;
      throw reason;
    } finally {
      const next = new Set(busyAppIds.value);
      next.delete(appId);
      busyAppIds.value = next;
    }
  }

  function replaceInstalled(installed: InstalledPlugin) {
    apps.value = [...apps.value.filter((app) => app.appId !== installed.appId), installed];
  }

  async function completeCatalogInstall(operationId: string) {
    error.value = null;
    try {
      const result = await api.completeCatalogInstall(operationId);
      applyOperation(result.operation);
      replaceInstalled(result.installed);
      await refreshHistory();
      return result.installed;
    } catch (reason) {
      error.value = commandError(reason);
      throw reason;
    }
  }

  async function failCatalogInstall(operationId: string) {
    try {
      const next = await api.failCatalogInstall(operationId);
      applyOperation(next);
      await refreshHistory();
      return next;
    } catch (reason) {
      error.value = commandError(reason);
      throw reason;
    }
  }

  async function cancelCatalogInstall(operationId: string) {
    try {
      const next = await api.cancelCatalogInstall(operationId);
      applyOperation(next);
      return next;
    } catch (reason) {
      error.value = commandError(reason);
      throw reason;
    }
  }

  async function getOperation(operationId: string) {
    const next = await api.getOperation(operationId);
    applyOperation(next);
    return next;
  }

  async function setEnabled(appId: string, enabled: boolean) {
    busyAppIds.value = new Set(busyAppIds.value).add(appId);
    error.value = null;
    try {
      await api.setEnabled(appId, enabled);
      apps.value = apps.value.map((app) =>
        app.appId === appId ? { ...app, enabled } : app
      );
      await refreshHistory();
    } catch (reason) {
      error.value = commandError(reason);
      throw reason;
    } finally {
      const next = new Set(busyAppIds.value);
      next.delete(appId);
      busyAppIds.value = next;
    }
  }

  async function uninstall(appId: string, deleteData: boolean) {
    busyAppIds.value = new Set(busyAppIds.value).add(appId);
    error.value = null;
    try {
      await api.uninstall(appId, deleteData);
      apps.value = apps.value.filter((app) => app.appId !== appId);
      await refreshHistory();
    } catch (reason) {
      error.value = commandError(reason);
      throw reason;
    } finally {
      const next = new Set(busyAppIds.value);
      next.delete(appId);
      busyAppIds.value = next;
    }
  }

  return {
    apps,
    nativeServiceStatuses,
    history,
    catalog,
    catalogDownloadSettings,
    catalogDownloadSettingsLoading,
    preview,
    loading,
    catalogLoading,
    catalogRefreshing,
    busyAppIds,
    error,
    catalogError,
    operation,
    operationForApp,
    operationIsActive,
    navigationTools,
    catalogApps,
    load,
    inspect,
    install,
    installCatalog,
    updateCatalog,
    completeCatalogInstall,
    failCatalogInstall,
    cancelCatalogInstall,
    getOperation,
    replaceInstalled,
    refreshCatalog,
    updateCatalogDownloadSettings,
    setEnabled,
    uninstall
  };
}

export type PluginStoreController = ReturnType<typeof usePluginStore>;
