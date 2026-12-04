<script setup lang="ts">
import { computed, onMounted, ref, watch, watchEffect } from 'vue';
import { open } from '@tauri-apps/plugin-dialog';
import {
  NAlert,
  NButton,
  NCheckbox,
  NEmpty,
  NInput,
  NModal,
  NProgress,
  NSpin,
  NTag,
  NTooltip,
  useMessage
} from 'naive-ui';

import type { PluginStoreController } from '../../composables/usePluginStore';
import type { ManagedCatalogApp, NativeServiceStatus, PluginHistoryRecord, PluginOperationSnapshot } from './types';
import type { Tool } from '../../types/tool';
import PluginInstallProbe from './PluginInstallProbe.vue';
import PluginPermissionConsent from './PluginPermissionConsent.vue';
import {
  catalogRowStatus,
  catalogRowVersion,
  permissionConfirmationComplete
} from './catalogMerge';
import { applicationDisplayName } from './applicationDisplayName';
import {
  createCatalogBatchPlan,
  createCatalogBatchState,
  finishCatalogBatchItem,
  nextCatalogBatchItem,
  startNextCatalogBatchItem,
  summarizeCatalogBatch,
  type BatchMode,
  type CatalogBatchError,
  type CatalogBatchState
} from './catalogBatch';
import {
  retryCatalogBatchCleanup,
  settleCatalogBatchOperation,
  type CatalogBatchCleanup
} from './catalogBatchSettlement';

type View = 'catalog' | 'installed' | 'history';
type ManagedApp = {
  key: string;
  id: string;
  name: string;
  description: string;
  source: 'builtin' | 'plugin';
  version: string;
  enabled: boolean;
  publisher: string;
  permissions: string[];
  installedAt: string;
  nativeServiceStatus?: NativeServiceStatus;
  toolId?: string;
};

const props = defineProps<{
  builtinTools: Tool[];
  store: PluginStoreController;
}>();

const emit = defineEmits<{
  open: [id: string];
  batchRunning: [running: boolean];
}>();

const message = useMessage();
const view = ref<View>('catalog');
const query = ref('');
const selectedCatalogId = ref('');
const selectedInstalledKey = ref('');
const installPath = ref('');
const previewOpen = ref(false);
const acceptedLocalPermissions = ref<string[]>([]);
const installing = ref(false);
const catalogInstallOpen = ref(false);
const catalogOperationMode = ref<'install' | 'update'>('install');
const acceptedCatalogPermissions = ref<string[]>([]);
const uninstallOpen = ref(false);
const deleteData = ref(false);
const deleteDataConfirmOpen = ref(false);
const batchMode = ref<BatchMode>('install');
const batchIncludeUpgrades = ref(false);
const batchState = ref<CatalogBatchState | null>(null);
const batchOpen = ref(false);
const batchRunning = ref(false);
const acceptedBatchPermissions = ref<Record<string, string[]>>({});
const batchOperationId = ref<string | null>(null);
const batchPreviousOperationId = ref<string | null>(null);
const batchSettling = ref(false);
const batchCleanup = ref<CatalogBatchCleanup | null>(null);

watch(batchRunning, (running) => emit('batchRunning', running), { flush: 'sync' });

const batchPlan = computed(() => createCatalogBatchPlan(
  props.store.catalogApps.value, batchMode.value, batchIncludeUpgrades.value
));
const batchDisplayState = computed(() => batchState.value ?? createCatalogBatchState(batchPlan.value));
const batchSummary = computed(() => summarizeCatalogBatch(batchDisplayState.value));
const batchPermissionsConfirmed = computed(() => batchPlan.value.items.every((item) =>
  permissionConfirmationComplete(item.permissions, acceptedBatchPermissions.value[item.appId] ?? [])
));
const batchActiveItem = computed(() => batchState.value?.items.find((item) => item.status === 'running') ?? null);
const batchOperation = computed(() => {
  const item = batchActiveItem.value;
  if (!item) return null;
  const operation = props.store.operationForApp(item.appId);
  if (!operation) return null;
  return batchOperationId.value
    ? operation.operationId === batchOperationId.value ? operation : null
    : operation.operationId !== batchPreviousOperationId.value ? operation : null;
});
const batchProbeOperation = computed(() => {
  const operation = batchOperation.value;
  return batchOperationId.value && operation?.stage === 'health-check' && operation.entry && !batchSettling.value && !batchCleanup.value
    ? operation : null;
});
const batchActionsUnavailable = computed(() =>
  batchRunning.value || installing.value || props.store.busyAppIds.value.size > 0 ||
  props.store.catalogLoading.value || props.store.catalogRefreshing.value ||
  props.store.catalogApps.value.some((app) => props.store.operationIsActive(app.appId)) ||
  props.store.apps.value.some((app) => props.store.operationIsActive(app.appId))
);

watch(batchPlan, () => {
  if (!batchRunning.value && !batchState.value) acceptedBatchPermissions.value = {};
});

const installedApps = computed<ManagedApp[]>(() => [
  ...props.builtinTools
    .filter((tool) => tool.source !== 'platform')
    .map((tool) => ({
      key: `builtin:${tool.id}`,
      id: tool.id,
      name: tool.name,
      description: tool.description,
      source: 'builtin' as const,
      version: '随平台',
      enabled: true,
      publisher: 'AT Tool',
      permissions: [],
      installedAt: '',
      toolId: tool.id
    })),
  ...props.store.apps.value.map((app) => ({
    key: `plugin:${app.appId}`,
    id: app.appId,
    name: applicationDisplayName(app),
    description: `${app.publisherName} 提供的独立应用`,
    source: 'plugin' as const,
    version: app.version,
    enabled: app.enabled,
    publisher: app.publisherName,
    permissions: app.permissions,
    installedAt: app.installedAt,
    nativeServiceStatus: props.store.nativeServiceStatuses.value.get(app.appId),
    toolId: `plugin:${app.appId}`
  }))
]);

const searchText = computed(() => query.value.trim().toLocaleLowerCase());
const filteredCatalogApps = computed(() =>
  props.store.catalogApps.value.filter((app) =>
    !searchText.value ||
    `${app.name}\n${app.appId}`.toLocaleLowerCase().includes(searchText.value)
  )
);
const filteredInstalledApps = computed(() =>
  installedApps.value.filter((app) =>
    !searchText.value ||
    `${app.name}\n${app.id}`.toLocaleLowerCase().includes(searchText.value)
  )
);
const selectedCatalog = computed<ManagedCatalogApp | null>(() =>
  props.store.catalogApps.value.find((app) => app.appId === selectedCatalogId.value) ?? null
);
const selectedInstalled = computed(() =>
  installedApps.value.find((app) => app.key === selectedInstalledKey.value) ?? null
);
const preview = computed(() => props.store.preview.value);
const localPermissionsConfirmed = computed(() =>
  preview.value !== null && permissionConfirmationComplete(preview.value.permissions, acceptedLocalPermissions.value)
);
const storeError = computed(() => props.store.error.value);
const catalogError = computed(() => props.store.catalogError.value);
const catalog = computed(() => props.store.catalog.value);
const selectedOperation = computed(() =>
  selectedCatalog.value ? props.store.operationForApp(selectedCatalog.value.appId) : null
);
const selectedRemoteBusy = computed(() => {
  const appId = selectedCatalog.value?.appId;
  if (!appId) return false;
  if (props.store.busyAppIds.value.has(appId)) return true;
  return props.store.operationIsActive(appId);
});
const installProbeOperation = computed(() => {
  if (batchRunning.value) return batchProbeOperation.value;
  const operation = selectedOperation.value;
  return operation?.stage === 'health-check' && operation.entry && props.store.operationIsActive(operation.appId)
    ? operation : null;
});

function activeOperationForApp(appId: string) {
  return props.store.operationIsActive(appId) ? props.store.operationForApp(appId) : null;
}
const installProgress = computed(() => {
  const current = selectedOperation.value;
  if (!current?.totalBytes) return 0;
  return Math.min(100, Math.round((current.downloadedBytes / current.totalBytes) * 100));
});
const requiredCatalogPermissions = computed(() => {
  const app = selectedCatalog.value;
  if (!app) return [];
  return catalogOperationMode.value === 'update' ? app.addedPermissions : app.permissions;
});
const catalogPermissionsConfirmed = computed(() =>
  permissionConfirmationComplete(
    requiredCatalogPermissions.value,
    acceptedCatalogPermissions.value
  )
);
const busy = computed(() =>
  selectedInstalled.value?.source === 'plugin' &&
  props.store.busyAppIds.value.has(selectedInstalled.value.id)
);

watchEffect(() => {
  if (
    !selectedCatalogId.value ||
    !filteredCatalogApps.value.some((app) => app.appId === selectedCatalogId.value)
  ) {
    selectedCatalogId.value = filteredCatalogApps.value[0]?.appId ?? '';
  }
});

watchEffect(() => {
  if (
    !selectedInstalledKey.value ||
    !filteredInstalledApps.value.some((app) => app.key === selectedInstalledKey.value)
  ) {
    selectedInstalledKey.value = filteredInstalledApps.value[0]?.key ?? '';
  }
});

onMounted(() => {
  void refreshCatalog(false);
});

async function refreshCatalog(notify = true) {
  if (batchRunning.value) return;
  try {
    await props.store.refreshCatalog();
    if (notify) message.success('应用目录已刷新');
  } catch {
    // The stable command error is rendered in-page.
  }
}

async function choosePackage() {
  if (batchRunning.value) return;
  const path = await open({
    multiple: false,
    filters: [{ name: 'AT Tool 应用包', extensions: ['atpkg'] }]
  });
  if (typeof path !== 'string') return;
  installPath.value = path;
  acceptedLocalPermissions.value = [];
  try {
    await props.store.inspect(path);
    previewOpen.value = true;
  } catch {
    // The stable command error is rendered in-page.
  }
}

async function confirmInstall() {
  if (batchRunning.value || !localPermissionsConfirmed.value || !installPath.value) return;
  installing.value = true;
  try {
    const installed = await props.store.install(installPath.value);
    previewOpen.value = false;
    selectedInstalledKey.value = `plugin:${installed.appId}`;
    view.value = 'installed';
    message.success(`${applicationDisplayName(installed)} 已安装`);
  } catch {
    // The stable command error is rendered in-page.
  } finally {
    installing.value = false;
  }
}

function requestCatalogInstall() {
  if (batchRunning.value || !selectedCatalog.value?.remoteActionsAllowed || selectedRemoteBusy.value) return;
  catalogOperationMode.value = 'install';
  acceptedCatalogPermissions.value = [];
  catalogInstallOpen.value = true;
}

function requestCatalogUpdate() {
  const app = selectedCatalog.value;
  if (batchRunning.value || !app?.remoteActionsAllowed || !app.updateAvailable || selectedRemoteBusy.value) return;
  catalogOperationMode.value = 'update';
  acceptedCatalogPermissions.value = [];
  catalogInstallOpen.value = true;
}

async function confirmCatalogInstall() {
  const app = selectedCatalog.value;
  if (batchRunning.value || !app || !catalogPermissionsConfirmed.value || selectedRemoteBusy.value) return;
  try {
    if (catalogOperationMode.value === 'update') {
      await props.store.updateCatalog(app.appId, [...acceptedCatalogPermissions.value]);
    } else {
      await props.store.installCatalog(app.appId, [...acceptedCatalogPermissions.value]);
    }
  } catch {
    // The stable command error is rendered in-page.
  }
}

function canRetry(record: PluginHistoryRecord) {
  if (batchRunning.value) return false;
  if (record.result !== 'failed') return false;
  const app = props.store.catalogApps.value.find((catalogApp) => catalogApp.appId === record.appId);
  if (!app?.remoteActionsAllowed) return false;
  if (record.action === 'install') return !app.installedVersion;
  return record.action === 'update' && app.updateAvailable;
}

function requestHistoryRetry(record: PluginHistoryRecord) {
  if (batchRunning.value) return;
  const app = props.store.catalogApps.value.find((catalogApp) => catalogApp.appId === record.appId);
  if (!app?.remoteActionsAllowed) {
    message.error('当前目录无法提供此应用，请刷新目录后重试');
    return;
  }
  selectedCatalogId.value = app.appId;
  catalogOperationMode.value = record.action === 'install' ? 'install' : 'update';
  acceptedCatalogPermissions.value = [];
  catalogInstallOpen.value = true;
}

async function completeCatalogInstall() {
  if (batchRunning.value) return;
  const current = selectedOperation.value;
  if (!current || current.stage !== 'health-check') return;
  try {
    const installed = await props.store.completeCatalogInstall(current.operationId);
    catalogInstallOpen.value = false;
    selectedInstalledKey.value = `plugin:${installed.appId}`;
    view.value = 'installed';
    message.success(`${applicationDisplayName(installed)} 已${catalogOperationMode.value === 'update' ? '升级' : '安装'}`);
  } catch {
    // The stable command error is rendered in-page.
  }
}

async function failCatalogInstall() {
  if (batchRunning.value) return;
  const current = selectedOperation.value;
  if (!current || current.stage !== 'health-check') return;
  try {
    await props.store.failCatalogInstall(current.operationId);
  } catch {
    // The stable command error is rendered in-page.
  }
}

function requestBatchInstall() {
  requestBatch('install');
}

function requestBatchUpgrade() {
  requestBatch('upgrade');
}

function requestBatch(mode: BatchMode) {
  if (batchActionsUnavailable.value) return;
  batchMode.value = mode;
  batchIncludeUpgrades.value = false;
  batchState.value = null;
  batchCleanup.value = null;
  acceptedBatchPermissions.value = {};
  batchOpen.value = true;
}

async function startBatch() {
  if (batchActionsUnavailable.value || batchState.value || !batchPermissionsConfirmed.value || !batchPlan.value.items.length) return;
  batchState.value = createCatalogBatchState(batchPlan.value);
  batchRunning.value = true;
  await startNextBatchItem();
}

function batchFailure(reason?: unknown, operation?: PluginOperationSnapshot | null): CatalogBatchError {
  const stable = props.store.error.value;
  if (stable) return { code: stable.code, message: stable.message };
  if (operation?.errorCode) return { code: operation.errorCode, message: operation.message ?? '应用操作失败' };
  return { code: 'PLUGIN_INSTALL_FAILED', message: String(reason ?? '应用操作失败') };
}

async function startNextBatchItem() {
  while (batchRunning.value && batchState.value) {
    const next = nextCatalogBatchItem(batchState.value);
    if (!next) {
      if (batchSummary.value.done) batchRunning.value = false;
      return;
    }
    batchState.value = startNextCatalogBatchItem(batchState.value);
    batchPreviousOperationId.value = props.store.operationForApp(next.appId)?.operationId ?? null;
    batchOperationId.value = null;
    try {
      const operation = next.action === 'update'
        ? await props.store.updateCatalog(next.appId, [...(acceptedBatchPermissions.value[next.appId] ?? [])])
        : await props.store.installCatalog(next.appId, [...(acceptedBatchPermissions.value[next.appId] ?? [])]);
      batchOperationId.value = operation.operationId;
      if (operation.stage !== 'complete' && operation.stage !== 'error' && operation.stage !== 'rolled-back') return;
      batchState.value = finishCatalogBatchItem(batchState.value, operation.stage === 'complete'
        ? { status: 'succeeded' }
        : { status: 'failed', error: batchFailure(undefined, operation) });
    } catch (reason) {
      batchState.value = finishCatalogBatchItem(batchState.value, { status: 'failed', error: batchFailure(reason) });
    }
    batchOperationId.value = null;
  }
}

async function handleBatchProbeReady() {
  await settleBatchProbe(true);
}

async function handleBatchProbeFailed() {
  await settleBatchProbe(false);
}

const batchSettlementOptions = {
  complete: (operationId: string) => props.store.completeCatalogInstall(operationId),
  getOperation: (operationId: string) => props.store.getOperation(operationId),
  cleanup: async (operationId: string): Promise<CatalogBatchError> => {
    const failed = await props.store.failCatalogInstall(operationId);
    if (!['error', 'rolled-back', 'complete'].includes(failed.stage)) {
      throw { code: 'PLUGIN_CLEANUP_INCOMPLETE', message: '操作仍在执行，请重试清理' };
    }
    return {
      code: failed.errorCode ?? 'PLUGIN_HEALTH_CHECK_FAILED',
      message: failed.message ?? '应用健康检查失败'
    };
  },
  error: (reason: unknown) => batchFailure(reason)
};

async function settleBatchProbe(ready: boolean) {
  const operation = batchProbeOperation.value;
  if (!batchRunning.value || !batchState.value || !operation || batchSettling.value || batchCleanup.value) return;
  batchSettling.value = true;
  try {
    const result = await settleCatalogBatchOperation(batchState.value, operation.operationId, ready, batchSettlementOptions);
    batchState.value = result.state;
    batchCleanup.value = result.cleanup;
    if (!result.cleanup) batchOperationId.value = null;
  } finally {
    batchSettling.value = false;
  }
  if (!batchCleanup.value) await startNextBatchItem();
}

async function retryBatchCleanup() {
  if (!batchRunning.value || !batchState.value || !batchCleanup.value || batchSettling.value) return;
  batchSettling.value = true;
  try {
    const result = await retryCatalogBatchCleanup(batchState.value, batchCleanup.value, batchSettlementOptions);
    batchState.value = result.state;
    batchCleanup.value = result.cleanup;
    if (!result.cleanup) batchOperationId.value = null;
  } finally {
    batchSettling.value = false;
  }
  if (!batchCleanup.value) await startNextBatchItem();
}

function openCatalogApp() {
  const app = selectedCatalog.value;
  if (app?.installedVersion && app.enabled) emit('open', `plugin:${app.appId}`);
}

async function toggleSelected() {
  if (batchRunning.value) return;
  const app = selectedInstalled.value;
  if (!app || app.source !== 'plugin') return;
  try {
    await props.store.setEnabled(app.id, !app.enabled);
    message.success(app.enabled ? '应用已停用' : '应用已启用');
  } catch {
    // The stable command error is rendered in-page.
  }
}

function requestUninstall() {
  if (batchRunning.value) return;
  deleteData.value = false;
  uninstallOpen.value = true;
}

function continueUninstall() {
  if (deleteData.value) {
    uninstallOpen.value = false;
    deleteDataConfirmOpen.value = true;
    return;
  }
  void performUninstall(false);
}

async function performUninstall(removeData: boolean) {
  if (batchRunning.value) return;
  const app = selectedInstalled.value;
  if (!app || app.source !== 'plugin') return;
  try {
    await props.store.uninstall(app.id, removeData);
    uninstallOpen.value = false;
    deleteDataConfirmOpen.value = false;
    message.success(removeData ? '应用和用户数据已删除' : '应用已卸载，用户数据已保留');
  } catch {
    // The stable command error is rendered in-page.
  }
}

function switchView(next: View) {
  view.value = next;
  query.value = '';
}

function actionLabel(action: string) {
  return { install: '安装', update: '升级', rollback: '自动回滚', enable: '启用', disable: '停用', uninstall: '卸载' }[action] ?? action;
}

function operationStageLabel(stage: string) {
  return {
    download: '下载制品',
    verify: '验证签名与完整性',
    staging: '准备隔离环境',
    'health-check': 'Host API 健康检查',
    activate: '激活应用',
    complete: '安装完成',
    'rolled-back': '已自动回滚',
    error: '安装失败'
  }[stage] ?? stage;
}

function formatBytes(bytes: number) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}
</script>

<template>
  <section class="manager">
    <header class="manager-header">
      <div>
        <h2>应用管理</h2>
        <p>发现官方应用并管理本机安装状态。</p>
      </div>
      <div class="header-actions">
        <n-tooltip>
          <template #trigger>
            <n-button
              secondary
              circle
              aria-label="刷新应用目录"
              :loading="store.catalogRefreshing.value"
              :disabled="batchRunning"
              @click="refreshCatalog()"
            >
              <template #icon>
                <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
                  <path d="M20 6v5h-5" />
                  <path d="M4 18v-5h5" />
                  <path d="M6.1 9A7 7 0 0 1 18.4 6L20 8" />
                  <path d="M17.9 15A7 7 0 0 1 5.6 18L4 16" />
                </svg>
              </template>
            </n-button>
          </template>
          刷新应用目录
        </n-tooltip>
        <n-button secondary :disabled="batchRunning" @click="choosePackage">
          <template #icon>
            <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
              <path d="M12 3v12" />
              <path d="m7 10 5 5 5-5" />
              <path d="M5 21h14" />
            </svg>
          </template>
          安装本地应用包
        </n-button>
      </div>
    </header>

    <n-alert v-if="storeError" type="error" :bordered="false" closable @close="store.error.value = null">
      <strong>{{ storeError.code }}</strong> · {{ storeError.message }}
      <span v-if="storeError.correlationId" class="correlation">{{ storeError.correlationId }}</span>
    </n-alert>

    <nav class="view-tabs" role="tablist" aria-label="应用管理视图">
      <button :class="{ active: view === 'catalog' }" type="button" @click="switchView('catalog')">
        应用目录
      </button>
      <button :class="{ active: view === 'installed' }" type="button" @click="switchView('installed')">
        已安装 <span>{{ installedApps.length }}</span>
      </button>
      <button :class="{ active: view === 'history' }" type="button" @click="switchView('history')">
        操作记录
      </button>
    </nav>

    <div v-if="view !== 'history'" class="toolbar">
      <n-input
        v-model:value="query"
        clearable
        :placeholder="view === 'catalog' ? '搜索应用目录' : '搜索已安装应用'"
      />
      <div v-if="view === 'catalog'" class="catalog-actions">
        <n-button size="small" secondary :disabled="batchActionsUnavailable || !catalog" @click="requestBatchInstall">一键安装</n-button>
        <n-button size="small" secondary :disabled="batchActionsUnavailable || !catalog" @click="requestBatchUpgrade">一键升级</n-button>
      </div>
      <span v-if="view === 'catalog' && catalog" class="catalog-meta">
        Catalog #{{ catalog.catalogSequence }} · {{ new Date(catalog.generatedAt).toLocaleString() }}
      </span>
    </div>

    <div v-if="view === 'catalog'" class="tab-content">
      <n-alert
        v-if="catalogError && catalog"
        type="warning"
        :bordered="false"
        closable
        @close="store.catalogError.value = null"
      >
        <strong>{{ catalogError.code }}</strong> · {{ catalogError.message }}，当前继续显示上次有效目录。
      </n-alert>

      <div v-if="(store.catalogLoading.value || store.catalogRefreshing.value) && !catalog" class="state-box">
        <n-spin size="small" />
        <span>正在验证应用目录</span>
      </div>

      <div v-else-if="catalogError && !catalog" class="state-box">
        <n-empty description="应用目录暂时不可用">
          <template #extra>
            <div class="state-actions">
              <span class="error-code">{{ catalogError.code }}</span>
              <n-button size="small" secondary :disabled="batchRunning" @click="refreshCatalog()">重试</n-button>
            </div>
          </template>
        </n-empty>
      </div>

      <div v-else-if="catalog?.expired" class="state-box">
        <n-empty description="应用目录已过期">
          <template #extra>
            <div class="state-actions">
              <n-button size="small" secondary :disabled="batchRunning" @click="refreshCatalog()">刷新目录</n-button>
              <n-button size="small" @click="switchView('installed')">查看已安装</n-button>
            </div>
          </template>
        </n-empty>
      </div>

      <div v-else-if="catalog && !filteredCatalogApps.length" class="state-box">
        <n-empty :description="query ? '没有匹配的应用' : '应用目录为空'" />
      </div>

      <div v-else-if="selectedCatalog" class="workspace">
        <aside class="app-list">
          <div class="rows">
            <button
              v-for="app in filteredCatalogApps"
              :key="app.appId"
              type="button"
              class="app-row"
              :class="{ active: selectedCatalogId === app.appId }"
              @click="selectedCatalogId = app.appId"
            >
              <span class="app-glyph">{{ app.name.slice(0, 1).toUpperCase() }}</span>
              <span class="row-main">
                <strong>{{ app.name }}</strong>
                <span class="app-description">{{ app.description }}</span>
              </span>
              <span class="row-meta">
                <n-tag size="small" :type="catalogRowStatus(app, activeOperationForApp(app.appId)).type" :bordered="false">
                  {{ catalogRowStatus(app, activeOperationForApp(app.appId)).label }}
                </n-tag>
                <span class="mono">{{ catalogRowVersion(app) }}</span>
              </span>
            </button>
          </div>
        </aside>

        <article class="detail">
          <div class="detail-title">
            <span class="detail-glyph">{{ selectedCatalog.name.slice(0, 1).toUpperCase() }}</span>
            <div>
              <h3>{{ selectedCatalog.name }}</h3>
              <p>{{ selectedCatalog.description }}</p>
            </div>
            <n-tag type="success" :bordered="false">官方签名</n-tag>
          </div>

          <dl class="metadata">
            <div><dt>应用 ID</dt><dd class="mono">{{ selectedCatalog.appId }}</dd></div>
            <div><dt>发布者</dt><dd>{{ selectedCatalog.publisherName }}</dd></div>
            <div><dt>最新版本</dt><dd class="mono">{{ selectedCatalog.latestVersion }}</dd></div>
            <div><dt>已安装版本</dt><dd class="mono">{{ selectedCatalog.installedVersion ?? '未安装' }}</dd></div>
            <div><dt>Host API</dt><dd class="mono">{{ selectedCatalog.hostApiMin }} - {{ selectedCatalog.hostApiMax }}</dd></div>
            <div><dt>发布时间</dt><dd>{{ new Date(selectedCatalog.publishedAt).toLocaleString() }}</dd></div>
          </dl>

          <section v-if="selectedCatalog.target" class="detail-section">
            <h4>当前系统制品</h4>
            <dl class="target-grid">
              <div><dt>Target</dt><dd class="mono">{{ selectedCatalog.target.os }} / {{ selectedCatalog.target.arch }}</dd></div>
              <div><dt>文件</dt><dd class="mono">{{ selectedCatalog.target.fileName }}</dd></div>
              <div><dt>大小</dt><dd>{{ formatBytes(selectedCatalog.target.size) }}</dd></div>
              <div><dt>SHA-256</dt><dd class="mono hash">{{ selectedCatalog.target.sha256 }}</dd></div>
            </dl>
          </section>
          <n-alert v-else type="warning" :bordered="false">当前系统没有可用制品。</n-alert>

          <section class="detail-section">
            <h4>版本说明</h4>
            <p>{{ selectedCatalog.notes || '无版本说明' }}</p>
          </section>

          <section class="detail-section">
            <h4>权限</h4>
            <div class="permission-list">
              <span v-for="permission in selectedCatalog.permissions" :key="permission" class="permission mono">
                {{ permission }}
              </span>
            </div>
          </section>

          <section v-if="selectedOperation" class="operation-state">
            <div>
              <strong>{{ operationStageLabel(selectedOperation.stage) }}</strong>
              <span class="mono">{{ selectedOperation.operationId }}</span>
            </div>
            <n-progress
              v-if="selectedOperation.stage === 'download'"
              type="line"
              :percentage="installProgress"
              :show-indicator="false"
            />
            <span v-if="selectedOperation.stage === 'download'">
              {{ formatBytes(selectedOperation.downloadedBytes) }} / {{ formatBytes(selectedOperation.totalBytes) }}
            </span>
            <n-alert v-if="selectedOperation.errorCode" type="error" :bordered="false">
              <strong>{{ selectedOperation.errorCode }}</strong> · {{ selectedOperation.message }}
              <span class="correlation">{{ selectedOperation.correlationId }}</span>
            </n-alert>
          </section>

          <div class="actions">
            <template v-if="selectedCatalog.installedVersion">
              <n-button
                type="primary"
                :disabled="!selectedCatalog.enabled"
                @click="openCatalogApp"
              >
                {{ selectedCatalog.enabled ? '打开' : '已停用' }}
              </n-button>
              <n-button
                v-if="selectedCatalog.updateAvailable"
                secondary
                :disabled="batchRunning || selectedRemoteBusy || !selectedCatalog.remoteActionsAllowed"
                :loading="selectedRemoteBusy"
                @click="requestCatalogUpdate"
              >升级</n-button>
            </template>
            <n-button
              v-else
              type="primary"
              :disabled="batchRunning || selectedRemoteBusy || !selectedCatalog.remoteActionsAllowed"
              :loading="selectedRemoteBusy"
              @click="requestCatalogInstall"
            >安装</n-button>
          </div>
        </article>
      </div>

      <div v-else class="state-box">
        <n-empty description="尚未获取应用目录" />
      </div>
    </div>

    <div v-else-if="view === 'installed'" class="tab-content">
      <div v-if="store.loading.value" class="state-box"><n-spin size="small" /> 正在读取应用</div>
      <div v-else-if="!filteredInstalledApps.length" class="state-box">
        <n-empty description="没有匹配的应用" />
      </div>
      <div v-else-if="selectedInstalled" class="workspace">
        <aside class="app-list">
          <div class="rows">
            <button
              v-for="app in filteredInstalledApps"
              :key="app.key"
              type="button"
              class="app-row"
              :class="{ active: selectedInstalledKey === app.key }"
              @click="selectedInstalledKey = app.key"
            >
              <span class="app-glyph">{{ app.name.slice(0, 1).toUpperCase() }}</span>
              <span class="row-main">
                <strong>{{ app.name }}</strong>
                <span class="app-id">{{ app.id }}</span>
              </span>
              <span class="row-meta">
                <n-tag size="small" :bordered="false">{{ app.source === 'builtin' ? '内置' : '应用' }}</n-tag>
                <span
                  :class="['state-dot', { off: !app.enabled || app.nativeServiceStatus?.state === 'unavailable' }]"
                >
                  {{ !app.enabled ? '停用' : app.nativeServiceStatus?.state === 'unavailable' ? '服务不可用' : '启用' }}
                </span>
              </span>
            </button>
          </div>
        </aside>

        <article class="detail">
          <div class="detail-title">
            <span class="detail-glyph">{{ selectedInstalled.name.slice(0, 1).toUpperCase() }}</span>
            <div>
              <h3>{{ selectedInstalled.name }}</h3>
              <p>{{ selectedInstalled.description }}</p>
            </div>
            <n-tag :type="selectedInstalled.enabled ? 'success' : 'default'" :bordered="false">
              {{ selectedInstalled.enabled ? '已启用' : '已停用' }}
            </n-tag>
          </div>

          <dl class="metadata">
            <div><dt>应用 ID</dt><dd class="mono">{{ selectedInstalled.id }}</dd></div>
            <div><dt>来源</dt><dd>{{ selectedInstalled.source === 'builtin' ? '平台内置' : '本地签名包' }}</dd></div>
            <div><dt>版本</dt><dd class="mono">{{ selectedInstalled.version }}</dd></div>
            <div><dt>发布者</dt><dd>{{ selectedInstalled.publisher }}</dd></div>
            <div v-if="selectedInstalled.installedAt"><dt>安装时间</dt><dd>{{ new Date(selectedInstalled.installedAt).toLocaleString() }}</dd></div>
          </dl>

          <n-alert
            v-if="selectedInstalled.nativeServiceStatus?.state === 'unavailable'"
            type="error"
            :bordered="false"
          >
            <strong>{{ selectedInstalled.nativeServiceStatus.errorCode }}</strong>
            · {{ selectedInstalled.nativeServiceStatus.message || '后台服务连接失败' }}
            <span v-if="selectedInstalled.nativeServiceStatus.correlationId" class="correlation">
              {{ selectedInstalled.nativeServiceStatus.correlationId }}
            </span>
          </n-alert>

          <section class="detail-section">
            <h4>权限</h4>
            <div v-if="selectedInstalled.permissions.length" class="permission-list">
              <span v-for="permission in selectedInstalled.permissions" :key="permission" class="permission mono">
                {{ permission }}
              </span>
            </div>
            <p v-else>平台内置能力，随主程序权限运行。</p>
          </section>

          <div class="actions">
            <n-button
              type="primary"
              :disabled="!selectedInstalled.enabled"
              @click="selectedInstalled.toolId && emit('open', selectedInstalled.toolId)"
            >
              打开
            </n-button>
            <template v-if="selectedInstalled.source === 'plugin'">
              <n-button secondary :loading="busy" :disabled="batchRunning" @click="toggleSelected">
                {{ selectedInstalled.enabled ? '停用' : '启用' }}
              </n-button>
              <n-button type="error" secondary :loading="busy" :disabled="batchRunning" @click="requestUninstall">卸载</n-button>
            </template>
          </div>
        </article>
      </div>
    </div>

    <div v-else class="history tab-content">
      <div class="history-head">
        <span>应用 / 动作</span><span>版本</span><span>检查步骤</span><span>时间 / 结果</span>
      </div>
      <div v-if="store.history.value.length" class="history-rows">
        <div v-for="record in store.history.value" :key="record.id" class="history-row">
          <div>
            <strong class="mono">{{ record.appId }}</strong>
            <span>{{ actionLabel(record.action) }}<template v-if="record.errorCode"> · {{ record.errorCode }}</template></span>
            <span v-if="record.operationId" class="mono">操作 ID {{ record.operationId }}</span>
            <span v-if="record.correlationId" class="mono">{{ record.correlationId }}</span>
          </div>
          <span class="mono">
            目标 {{ record.version }}
            <template v-if="record.finalAvailableVersion"><br>可用 {{ record.finalAvailableVersion }}</template>
          </span>
          <span class="steps">{{ record.steps.map(operationStageLabel).join(' · ') }}</span>
          <div>
            <span>{{ new Date(record.occurredAt).toLocaleString() }}</span>
            <n-tag size="small" :type="record.result === 'success' ? 'success' : record.result === 'rolled-back' ? 'warning' : 'error'" :bordered="false">
              {{ record.result === 'success' ? '成功' : record.result === 'rolled-back' ? '已回滚' : '失败' }}
            </n-tag>
            <n-button v-if="canRetry(record)" size="tiny" secondary @click="requestHistoryRetry(record)">
              重试
            </n-button>
          </div>
        </div>
      </div>
      <n-empty v-else description="暂无操作记录" />
    </div>

    <PluginInstallProbe
      v-if="installProbeOperation"
      :key="installProbeOperation.operationId"
      :operation="installProbeOperation"
      @ready="batchRunning ? handleBatchProbeReady() : completeCatalogInstall()"
      @failed="batchRunning ? handleBatchProbeFailed() : failCatalogInstall()"
    />

    <n-modal
      v-model:show="batchOpen"
      preset="card"
      :title="batchMode === 'install' ? '一键安装官方应用' : '一键升级官方应用'"
      class="install-modal"
      :mask-closable="!batchRunning"
      :close-on-esc="!batchRunning"
      :closable="!batchRunning"
    >
      <div class="batch-overview">
        <n-checkbox v-if="batchMode === 'install' && !batchState" v-model:checked="batchIncludeUpgrades">
          同时升级已有更新的应用
        </n-checkbox>
        <p v-if="!batchState">按列表顺序逐个执行，单个应用失败后继续处理其余应用。</p>
        <template v-else>
          <strong>{{ batchRunning ? `已处理 ${batchSummary.completed} / ${batchSummary.total}` : '批量操作完成' }}</strong>
          <n-progress type="line" color="var(--accent)" :show-indicator="false" :percentage="batchSummary.total ? Math.round(batchSummary.completed / batchSummary.total * 100) : 100" />
          <p aria-live="polite">成功 {{ batchSummary.succeeded }} · 失败 {{ batchSummary.failed }} · 跳过 {{ batchSummary.skipped }}</p>
        </template>
        <div v-if="batchRunning && batchActiveItem" class="batch-current" role="status">
          <strong>{{ batchActiveItem.name }}</strong>
          <span>{{ batchCleanup ? '等待清理完成' : batchOperation ? operationStageLabel(batchOperation.stage) : '正在开始' }}</span>
          <span v-if="batchOperation?.stage === 'download'" class="mono">
            {{ formatBytes(batchOperation.downloadedBytes) }} / {{ formatBytes(batchOperation.totalBytes) }}
          </span>
        </div>
        <n-alert v-if="batchCleanup" type="error" :bordered="false" role="alert">
          <strong class="mono">{{ batchCleanup.error.code }}</strong> · {{ batchCleanup.error.message }}
          <p>清理尚未完成，批量操作已暂停。请重试清理后继续。</p>
          <n-button size="small" :loading="batchSettling" :disabled="batchSettling" @click="retryBatchCleanup">重试清理</n-button>
        </n-alert>
      </div>
      <div class="batch-list">
        <n-empty v-if="!batchDisplayState.items.length" :description="batchDisplayState.skipped.length ? '没有可执行的应用' : batchMode === 'install' ? '没有待安装的应用' : '所有已安装应用均为最新版本'" />
        <section v-for="item in batchDisplayState.items" :key="item.appId" class="batch-item">
          <div class="batch-item-heading">
            <strong>{{ item.name }}</strong>
            <n-tag v-if="batchState" size="small" :bordered="false" :type="item.status === 'failed' ? 'error' : item.status === 'succeeded' ? 'success' : 'default'">
              {{ { pending: '等待中', running: '处理中', succeeded: '成功', failed: '失败' }[item.status] }}
            </n-tag>
            <span v-else>{{ actionLabel(item.action) }}</span>
          </div>
          <span class="mono batch-version">{{ item.fromVersion ?? '未安装' }} → {{ item.toVersion }}</span>
          <template v-if="!batchState">
            <h4>{{ item.action === 'update' ? '新增权限' : '请求权限' }}</h4>
            <PluginPermissionConsent
              v-if="item.permissions.length"
              :model-value="acceptedBatchPermissions[item.appId] ?? []"
              :permissions="item.permissions"
              @update:model-value="acceptedBatchPermissions[item.appId] = $event"
            />
            <p v-else>{{ item.action === 'update' ? '权限未增加，无需重复授权。' : '此应用不请求宿主权限。' }}</p>
          </template>
          <p v-if="item.error" class="batch-failure"><strong class="mono">{{ item.error.code }}</strong> · {{ item.error.message }}</p>
        </section>
        <section v-if="batchDisplayState.skipped.length" class="batch-skipped">
          <h4>跳过 {{ batchDisplayState.skipped.length }} 个应用</h4>
          <p v-for="item in batchDisplayState.skipped" :key="item.appId"><strong>{{ item.name }}</strong> · {{ item.reason }}</p>
        </section>
      </div>
      <template #footer>
        <div class="modal-actions">
          <n-button :disabled="batchRunning" @click="batchOpen = false">{{ batchState ? '关闭' : '取消' }}</n-button>
          <n-button
            v-if="!batchState || batchRunning"
            type="primary"
            :disabled="batchActionsUnavailable || !batchPermissionsConfirmed || !batchPlan.items.length"
            :loading="batchRunning"
            @click="startBatch"
          >{{ batchRunning ? '正在执行' : `确认并开始 (${batchPlan.items.length})` }}</n-button>
        </div>
      </template>
    </n-modal>

    <n-modal
      v-model:show="catalogInstallOpen"
      preset="card"
      :title="catalogOperationMode === 'update' ? '升级官方应用' : '安装官方应用'"
      class="install-modal"
      :mask-closable="false"
      :closable="!batchRunning"
      :close-on-esc="!batchRunning"
    >
      <template v-if="selectedCatalog">
        <div class="package-heading">
          <strong>{{ selectedCatalog.name }}</strong>
          <span class="mono">{{ selectedCatalog.latestVersion }}</span>
        </div>
        <dl class="preview-grid">
          <div><dt>发布者</dt><dd>{{ selectedCatalog.publisherName }}</dd></div>
          <div><dt>签名 Key</dt><dd class="mono">{{ selectedCatalog.publisherKeyId }}</dd></div>
          <div><dt>目标平台</dt><dd class="mono">{{ selectedCatalog.target?.os }} / {{ selectedCatalog.target?.arch }}</dd></div>
          <div><dt>制品大小</dt><dd>{{ formatBytes(selectedCatalog.target?.size ?? 0) }}</dd></div>
        </dl>
        <section class="permission-confirm">
          <h4>{{ catalogOperationMode === 'update' ? '新增权限' : '请求权限' }}</h4>
          <PluginPermissionConsent
            v-if="requiredCatalogPermissions.length"
            v-model="acceptedCatalogPermissions"
            :permissions="requiredCatalogPermissions"
            :disabled="batchRunning || selectedRemoteBusy"
          />
          <n-alert v-else-if="catalogOperationMode === 'update'" type="info" :bordered="false">
            权限未增加，无需重复授权；当前启停状态和用户数据保持不变。
          </n-alert>
          <div v-if="catalogOperationMode === 'update' && selectedCatalog.removedPermissions.length">
            <h4>不再请求</h4>
            <div class="permission-list">
              <span v-for="permission in selectedCatalog.removedPermissions" :key="permission" class="permission mono">
                {{ permission }}
              </span>
            </div>
          </div>
        </section>
        <section v-if="selectedOperation" class="operation-state modal-operation">
          <div>
            <strong>{{ operationStageLabel(selectedOperation.stage) }}</strong>
            <span class="mono">关联 ID {{ selectedOperation.correlationId }}</span>
          </div>
          <n-progress
            v-if="selectedOperation.stage === 'download'"
            type="line"
            :percentage="installProgress"
          />
          <n-alert v-if="selectedOperation.errorCode" type="error" :bordered="false">
            <strong>{{ selectedOperation.errorCode }}</strong> · {{ selectedOperation.message }}
          </n-alert>
        </section>
      </template>
      <template #footer>
        <div class="modal-actions">
          <n-button :disabled="batchRunning" @click="catalogInstallOpen = false">
            {{ selectedRemoteBusy ? '收起到后台' : '取消' }}
          </n-button>
          <n-button
            type="primary"
            :disabled="batchRunning || !catalogPermissionsConfirmed || selectedRemoteBusy"
            :loading="selectedRemoteBusy"
            @click="confirmCatalogInstall"
          >
            {{ selectedOperation?.stage === 'error' ? '重试' : catalogOperationMode === 'update' ? '下载并升级' : '下载并安装' }}
          </n-button>
        </div>
      </template>
    </n-modal>

    <n-modal v-model:show="previewOpen" preset="card" title="确认安装应用" class="install-modal" :mask-closable="!installing">
      <template v-if="preview">
        <div class="package-heading"><strong>{{ applicationDisplayName(preview) }}</strong><span class="mono">{{ preview.version }}</span></div>
        <dl class="preview-grid">
          <div><dt>应用 ID</dt><dd class="mono">{{ preview.appId }}</dd></div>
          <div><dt>发布者</dt><dd>{{ preview.publisherName }} · <span class="mono">{{ preview.publisherKeyId }}</span></dd></div>
          <div><dt>目标平台</dt><dd class="mono">{{ preview.targetOs }} / {{ preview.targetArch }}</dd></div>
          <div><dt>Host API</dt><dd class="mono">{{ preview.hostApiMin }} - {{ preview.hostApiMax }}</dd></div>
        </dl>
        <div class="checks">
          <span>签名有效</span><span>{{ Object.keys(preview.files).length }} 个文件 hash 有效</span><span>兼容性通过</span>
        </div>
        <section class="permission-confirm">
          <h4>请求权限</h4>
          <PluginPermissionConsent
            v-model="acceptedLocalPermissions"
            :permissions="preview.permissions"
            :disabled="installing"
          />
          <n-alert v-if="!preview.permissions.length" type="info" :bordered="false">此应用不请求宿主权限。</n-alert>
        </section>
        <n-alert v-if="installing" type="info" :bordered="false">正在执行 staging、入口健康检查与原子激活</n-alert>
      </template>
      <template #footer>
        <div class="modal-actions">
          <n-button :disabled="installing" @click="previewOpen = false">取消</n-button>
          <n-button type="primary" :disabled="!localPermissionsConfirmed" :loading="installing" @click="confirmInstall">安装</n-button>
        </div>
      </template>
    </n-modal>

    <n-modal v-model:show="uninstallOpen" preset="card" title="卸载应用" class="confirm-modal">
      <p>将移除应用程序包和导航入口。用户数据默认保留，可供以后重装或独立应用继续使用。</p>
      <n-checkbox v-model:checked="deleteData">同时删除用户数据</n-checkbox>
      <template #footer>
        <div class="modal-actions">
          <n-button @click="uninstallOpen = false">取消</n-button>
          <n-button type="error" @click="continueUninstall">继续</n-button>
        </div>
      </template>
    </n-modal>

    <n-modal v-model:show="deleteDataConfirmOpen" preset="card" title="确认删除用户数据" class="confirm-modal" @keydown.enter.prevent>
      <n-alert type="error" :bordered="false">此操作不可恢复，独立应用也将失去这些数据。</n-alert>
      <template #footer>
        <div class="modal-actions">
          <n-button @click="deleteDataConfirmOpen = false">返回</n-button>
          <n-button type="error" :loading="busy" @click="performUninstall(true)">删除应用和数据</n-button>
        </div>
      </template>
    </n-modal>
  </section>
</template>

<style scoped>
.manager { height: 100%; min-height: 0; display: flex; flex-direction: column; gap: 12px; overflow: hidden; }
.manager-header { flex: none; display: flex; align-items: center; justify-content: space-between; gap: 16px; }
.manager-header h2 { margin: 0; font-size: var(--fs-xl); font-weight: 600; letter-spacing: 0; }
.manager-header p, .detail-title p, .detail-section p { margin: 3px 0 0; color: var(--text-muted); font-size: var(--fs-xs); }
.header-actions, .actions, .state-actions, .modal-actions { display: flex; align-items: center; gap: 8px; }
.correlation { display: block; margin-top: 4px; font-family: var(--font-mono); font-size: var(--fs-xxs); }
.view-tabs { flex: none; display: flex; gap: 18px; border-bottom: 1px solid var(--line); }
.view-tabs button { position: relative; padding: 7px 1px 9px; border: 0; background: transparent; color: var(--text-muted); cursor: pointer; }
.view-tabs button.active { color: var(--text); }
.view-tabs button.active::after { position: absolute; right: 0; bottom: -1px; left: 0; height: 2px; background: var(--accent); content: ""; }
.view-tabs span { margin-left: 4px; color: var(--text-muted); font-size: var(--fs-xxs); }
.toolbar { flex: none; display: flex; align-items: center; gap: 12px; }
.toolbar :deep(.n-input) { width: min(360px, 55%); }
.catalog-meta { margin-left: auto; color: var(--text-muted); font-family: var(--font-mono); font-size: var(--fs-xxs); }
.catalog-actions { display: flex; flex: none; flex-wrap: wrap; gap: 8px; }
.batch-overview { display: grid; gap: 10px; padding-bottom: 12px; }
.batch-overview p, .batch-item p, .batch-skipped p { margin: 0; color: var(--text-muted); font-size: var(--fs-xs); overflow-wrap: anywhere; }
.batch-current { display: flex; flex-wrap: wrap; gap: 6px 12px; color: var(--text-muted); font-size: var(--fs-xs); overflow-wrap: anywhere; }
.batch-current strong { color: var(--text); }
.batch-list { max-height: 52vh; overflow: auto; border-top: 1px solid var(--line); }
.batch-item, .batch-skipped { display: grid; gap: 8px; padding: 14px 0; border-bottom: 1px solid var(--line); }
.batch-item-heading { display: flex; justify-content: space-between; align-items: flex-start; gap: 12px; }
.batch-item-heading strong { min-width: 0; overflow-wrap: anywhere; }
.batch-item-heading > span, .batch-item-heading :deep(.n-tag) { flex: none; }
.batch-item-heading > span, .batch-version { color: var(--text-muted); font-size: var(--fs-xs); }
.batch-version, .batch-item :deep(.permission-disclosure) { overflow-wrap: anywhere; }
.batch-item h4, .batch-skipped h4 { margin: 0; font-size: var(--fs-xs); }
.batch-item .batch-failure { color: var(--error); }
.tab-content { flex: 1; min-height: 0; display: flex; flex-direction: column; gap: 10px; overflow: hidden; }
.workspace { flex: 1; min-height: 0; display: grid; grid-template-columns: minmax(280px, .72fr) minmax(420px, 1.28fr); border: 1px solid var(--line); border-radius: var(--radius-md); overflow: hidden; background: var(--bg-elevated); }
.app-list { min-width: 0; min-height: 0; overflow: hidden; border-right: 1px solid var(--line); }
.rows { height: 100%; min-height: 0; overflow: auto; padding: 6px; }
.app-row { width: 100%; min-height: 68px; display: grid; grid-template-columns: 36px minmax(0, 1fr) auto; align-items: center; gap: 10px; padding: 8px; border: 0; border-radius: var(--radius); background: transparent; color: var(--text); text-align: left; cursor: pointer; }
.app-row:hover { background: var(--bg-elev-2); }
.app-row.active { background: var(--accent-soft); }
.app-glyph, .detail-glyph { display: grid; place-items: center; flex: none; border: 1px solid var(--line-strong); border-radius: var(--radius); background: var(--bg-elev-2); color: var(--accent); font-family: var(--font-mono); font-weight: 700; }
.app-glyph { width: 34px; height: 34px; }
.detail-glyph { width: 46px; height: 46px; font-size: var(--fs-lg); }
.row-main { min-width: 0; display: grid; gap: 3px; }
.row-main strong { font-size: var(--fs-md); }
.app-id, .app-description { overflow: hidden; color: var(--text-muted); font-size: var(--fs-xxs); text-overflow: ellipsis; white-space: nowrap; }
.app-id { font-family: var(--font-mono); }
.row-meta { display: grid; justify-items: end; gap: 5px; color: var(--text-muted); font-size: var(--fs-xxs); }
.state-dot { color: var(--accent); }
.state-dot.off { color: var(--text-muted); }
.detail { min-width: 0; min-height: 0; padding: 20px 22px; overflow: auto; }
.detail-title { display: flex; align-items: center; gap: 12px; padding-bottom: 16px; border-bottom: 1px solid var(--line); }
.detail-title > div { flex: 1; min-width: 0; }
.detail-title h3 { margin: 0; font-size: var(--fs-lg); letter-spacing: 0; }
.metadata, .preview-grid { display: grid; grid-template-columns: 1fr 1fr; margin: 16px 0; border: 1px solid var(--line); border-radius: var(--radius); overflow: hidden; }
.metadata > div, .preview-grid > div { min-width: 0; padding: 10px 12px; border-bottom: 1px solid var(--line); }
.metadata > div:nth-child(odd), .preview-grid > div:nth-child(odd) { border-right: 1px solid var(--line); }
.metadata dt, .preview-grid dt, .target-grid dt { color: var(--text-muted); font-size: var(--fs-xxs); }
.metadata dd, .preview-grid dd, .target-grid dd { margin: 4px 0 0; overflow-wrap: anywhere; font-size: var(--fs-xs); }
.detail-section { padding: 14px 0; border-bottom: 1px solid var(--line); }
.detail-section h4, .permission-confirm h4 { margin: 0 0 8px; font-size: var(--fs-xs); }
.target-grid { display: grid; grid-template-columns: 1fr 1fr; gap: 12px; margin: 0; }
.hash { word-break: break-all; }
.permission-list { display: flex; flex-wrap: wrap; gap: 6px; margin-bottom: 10px; }
.permission { padding: 4px 7px; border: 1px solid var(--line); border-radius: var(--radius-sm); background: var(--bg-elev-2); font-size: var(--fs-xxs); }
.operation-state { display: grid; gap: 8px; margin-top: 14px; padding: 12px; border: 1px solid var(--line); border-radius: var(--radius); background: var(--bg-elev-2); color: var(--text-muted); font-size: var(--fs-xxs); }
.operation-state > div { display: flex; justify-content: space-between; gap: 12px; }
.operation-state strong { color: var(--text); }
.modal-operation { margin-top: 16px; }
.actions { margin-top: 20px; }
.state-box { flex: 1; min-height: 0; display: flex; align-items: center; justify-content: center; gap: 8px; border: 1px solid var(--line); border-radius: var(--radius-md); background: var(--bg-elevated); color: var(--text-muted); }
.state-actions { justify-content: center; margin-top: 10px; }
.error-code { font-family: var(--font-mono); font-size: var(--fs-xxs); }
.history { border: 1px solid var(--line); border-radius: var(--radius-md); overflow: auto; background: var(--bg-elevated); }
.history-head, .history-row { display: grid; grid-template-columns: minmax(220px, 1fr) 140px minmax(220px, 1fr) 210px; gap: 12px; align-items: center; padding: 10px 14px; }
.history-head { position: sticky; top: 0; z-index: 1; border-bottom: 1px solid var(--line); background: var(--bg-elev-2); color: var(--text-muted); font-size: var(--fs-xxs); }
.history-row { border-bottom: 1px solid var(--line); font-size: var(--fs-xs); }
.history-row > div { display: grid; gap: 3px; }
.history-row > div:last-child { grid-template-columns: 1fr auto auto; align-items: center; }
.history-row span { color: var(--text-muted); }
.steps { overflow-wrap: anywhere; }
.package-heading { display: flex; justify-content: space-between; gap: 12px; }
.checks { display: flex; flex-wrap: wrap; gap: 6px; margin: 12px 0; }
.checks span { padding: 4px 7px; border-radius: var(--radius-sm); background: var(--accent-soft); color: var(--accent); font-size: var(--fs-xxs); }
.permission-confirm { display: grid; gap: 8px; margin-top: 14px; }
.confirm-modal p { color: var(--text-muted); line-height: 1.65; }
.mono { font-family: var(--font-mono); font-feature-settings: "tnum"; }
:global(.install-modal) { width: min(640px, 92vw); }
:global(.confirm-modal) { width: min(480px, 92vw); }
@media (max-width: 900px) {
  .toolbar { flex-wrap: wrap; }
  .catalog-meta { flex-basis: 100%; margin-left: 0; }
  .manager-header { align-items: flex-start; }
  .header-actions { flex-wrap: wrap; justify-content: flex-end; }
  .workspace { grid-template-columns: 1fr; grid-template-rows: minmax(180px, .8fr) minmax(240px, 1.2fr); }
  .app-list { border-right: 0; border-bottom: 1px solid var(--line); }
  .detail { overflow: auto; }
  .history-head { display: none; }
  .history-row { grid-template-columns: 1fr 1fr; }
}
@media (max-width: 620px) {
  .batch-list { max-height: 45vh; }
  .manager-header { display: grid; }
  .header-actions { justify-content: flex-start; }
  .toolbar { align-items: stretch; flex-direction: column; }
  .toolbar :deep(.n-input) { width: 100%; }
  .catalog-meta { margin-left: 0; overflow-wrap: anywhere; }
  .metadata, .preview-grid, .target-grid { grid-template-columns: 1fr; }
  .metadata > div:nth-child(odd), .preview-grid > div:nth-child(odd) { border-right: 0; }
  .history-row { grid-template-columns: 1fr; }
}
</style>
