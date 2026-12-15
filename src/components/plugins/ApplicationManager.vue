<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch, watchEffect } from 'vue';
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
import type { CatalogBatchController } from '../../composables/useCatalogBatchController';
import type { ManagedCatalogApp, NativeServiceStatus, PluginHistoryRecord } from './types';
import type { Tool } from '../../types/tool';
import PluginInstallProbe from './PluginInstallProbe.vue';
import PluginPermissionConsent from './PluginPermissionConsent.vue';
import {
  catalogRowStatus,
  catalogRowVersion,
  permissionConfirmationComplete
} from './catalogMerge';
import { droppedPackage } from './packageDrop';
import { developmentIdentity, manifestId } from './development';
import { applicationDisplayName } from './applicationDisplayName';
import {
  createCatalogBatchPlan,
  createCatalogBatchState,
  summarizeCatalogBatch,
  type BatchMode
} from './catalogBatch';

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
  development?: ReturnType<typeof developmentIdentity>;
  keyId?: string;
  hasService?: boolean;
  toolId?: string;
};

const props = defineProps<{
  builtinTools: Tool[];
  store: PluginStoreController;
  batchController: CatalogBatchController;
}>();

const emit = defineEmits<{
  open: [id: string];
  settings: [];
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
const batchOpen = ref(false);
const acceptedBatchPermissions = ref<Record<string, string[]>>({});
const catalogCancellingOperationId = ref<string | null>(null);
const batchState = props.batchController.state;
const batchRunning = props.batchController.running;
const batchCancelling = props.batchController.cancelling;
const batchActiveItem = props.batchController.activeItem;
const batchOperation = props.batchController.operation;
const batchSettling = props.batchController.settling;
const batchCleanup = props.batchController.cleanup;

const batchPlan = computed(() => createCatalogBatchPlan(
  props.store.catalogApps.value, batchMode.value, batchIncludeUpgrades.value
));
const batchDisplayState = computed(() => batchState.value ?? createCatalogBatchState(batchPlan.value));
const batchSummary = computed(() => summarizeCatalogBatch(batchDisplayState.value));
const batchDisplayMode = computed(() => batchState.value ? props.batchController.mode.value : batchMode.value);
const batchPermissionsConfirmed = computed(() => batchPlan.value.items.every((item) =>
  permissionConfirmationComplete(item.permissions, acceptedBatchPermissions.value[item.appId] ?? [])
));
const batchActionsUnavailable = computed(() =>
  batchRunning.value || installing.value || props.store.developerBusy.value || props.store.busyAppIds.value.size > 0 ||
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
    name: applicationDisplayName({ ...app, appId: manifestId(app.appId) }),
    development: developmentIdentity(app.appId),
    keyId: app.publisherKeyId,
    hasService: !!app.nativeService,
    description: developmentIdentity(app.appId) ? '本地开发包 · 独立测试数据' : `${app.publisherName} 提供的独立应用`,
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
    `${app.name}\n${manifestId(app.id)}\n${app.version}${app.development ? " DEV" : ""}`.toLocaleLowerCase().includes(searchText.value)
  )
);
const selectedCatalog = computed<ManagedCatalogApp | null>(() =>
  props.store.catalogApps.value.find((app) => app.appId === selectedCatalogId.value) ?? null
);
const selectedInstalled = computed(() =>
  installedApps.value.find((app) => app.key === selectedInstalledKey.value) ?? null
);
const developerStatus = computed(() => {
  const app = selectedInstalled.value;
  if (!app?.development || !app.hasService) return '';
  switch (app.nativeServiceStatus?.state) {
    case 'connected': return '运行中';
    case 'connecting': return '启动中';
    case 'recovering': return '恢复中';
    case 'unavailable': return '服务不可用';
    default: return '未启动';
  }
});
const preview = computed(() => props.store.preview.value);
const devPreview = computed(() => props.store.developmentPreview.value);
const replacingDev = computed(() => !!devPreview.value && installedApps.value.some(
  app => app.development?.appId === devPreview.value?.package.appId
));
const devTrusted = ref(false);
const localPermissionsConfirmed = computed(() =>
  (!devPreview.value || devTrusted.value) &&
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
  if (batchRunning.value) return null;
  const operation = selectedOperation.value;
  return operation?.stage === 'health-check' && operation.entry && props.store.operationIsActive(operation.appId)
    ? operation : null;
});
const selectedOperationCancellable = computed(() => {
  const operation = selectedOperation.value;
  return !batchRunning.value && Boolean(operation) &&
    ['download', 'verify', 'staging', 'health-check'].includes(operation!.stage) &&
    props.store.operationIsActive(operation!.appId);
});
const catalogCancelling = computed(() =>
  selectedOperation.value?.operationId === catalogCancellingOperationId.value
);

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

watch(selectedOperation, (operation) => {
  if (!catalogCancellingOperationId.value) return;
  if (!operation || operation.operationId !== catalogCancellingOperationId.value ||
      ['complete', 'rolled-back', 'error'].includes(operation.stage)) {
    catalogCancellingOperationId.value = null;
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

let disposed = false;

function discardPreview() {
  if (preview.value && !installing.value) {
    void props.store.discardPreview().catch(() => {});
  }
}

onBeforeUnmount(() => {
  disposed = true;
  discardPreview();
});

watch(previewOpen, (show) => {
  if (!show) discardPreview();
});

async function stopDev() {
  const app = selectedInstalled.value;
  if (!app?.development) return;
  try {
    await props.store.stopDevelopment(app.id, false);
    message.success('开发版已停止');
  } catch {
    return;
  }
}

const draggingPackage = ref(false);
const dropProgress = props.store.dropProgress;
const readingPercent = computed(() => {
  const progress = dropProgress.value;
  if (!progress || progress.received >= progress.size) return null;
  return Math.floor(progress.received * 100 / progress.size);
});
const inspecting = ref(false);
const packageBusy = computed(() =>
  batchRunning.value || inspecting.value || installing.value || props.store.developerBusy.value || previewOpen.value
);

function dragPackage(event: DragEvent) {
  const types = event.dataTransfer?.types;
  if (!types?.includes('Files') && !types?.includes('text/uri-list')) return;
  if (packageBusy.value) {
    event.preventDefault();
    if (event.dataTransfer) event.dataTransfer.dropEffect = 'none';
    return;
  }
  draggingPackage.value = true;
  if (!(event.target instanceof HTMLInputElement && event.target.type === 'file')) event.preventDefault();
}

function dropPackage(event: DragEvent) {
  const files = event.dataTransfer?.files;
  // WebKitGTK can expose only URI types on drop. Let its file input complete the native selection.
  if (!files?.length && event.target instanceof HTMLInputElement && event.target.type === 'file') {
    draggingPackage.value = false;
    return;
  }
  event.preventDefault();
  draggingPackage.value = false;
  if (files?.length) receivePackage(files);
}

function receivePackage(files: FileList) {
  draggingPackage.value = false;
  if (disposed || packageBusy.value) return;
  try {
    void inspectPackage(droppedPackage(files));
  } catch (error) {
    message.warning((error as Error).message);
  }
}

function inputPackage(event: Event) {
  const input = event.target as HTMLInputElement;
  if (input.files?.length) receivePackage(input.files);
  input.value = '';
}

async function choosePackage(development = false) {
  if (packageBusy.value) return;
  const path = await open({
    multiple: false,
    filters: [{ name: 'AT Tool 应用包', extensions: ['atpkg'] }]
  });
  if (!disposed && typeof path === 'string') await inspectPackage(path, development);
}

async function inspectPackage(source: string | File, development = false) {
  if (packageBusy.value) return;
  inspecting.value = true;
  acceptedLocalPermissions.value = [];
  devTrusted.value = false;
  try {
    if (typeof source === 'string') {
      installPath.value = source;
      if (development) await props.store.inspectDevelopment(source);
      else await props.store.inspect(source);
    } else {
      installPath.value = await props.store.inspectDrop(source);
    }
    if (disposed) { discardPreview(); return; }
    previewOpen.value = true;
  } catch {
    // The stable command error is rendered in-page.
  } finally {
    inspecting.value = false;
  }
}

async function confirmInstall() {
  if (installing.value || batchRunning.value || !localPermissionsConfirmed.value || !installPath.value) return;
  installing.value = true;
  try {
    const installed = devPreview.value
      ? await props.store.finishDevelopment(true)
      : await props.store.install(installPath.value);
    if (!installed) return;
    query.value = '';
    previewOpen.value = false;
    selectedInstalledKey.value = `plugin:${installed.appId}`;
    view.value = 'installed';
    message.success(`${applicationDisplayName(installed)} 已安装`);
  } catch {
    previewOpen.value = false;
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
  props.batchController.clear();
  batchMode.value = mode;
  batchIncludeUpgrades.value = false;
  acceptedBatchPermissions.value = {};
  batchOpen.value = true;
}

async function startBatch() {
  if (batchActionsUnavailable.value || batchState.value || !batchPermissionsConfirmed.value || !batchPlan.value.items.length) return;
  await props.batchController.start(
    batchPlan.value,
    acceptedBatchPermissions.value,
    batchMode.value
  );
}

async function cancelSelectedCatalogOperation() {
  const operation = selectedOperation.value;
  if (!operation || !selectedOperationCancellable.value || catalogCancelling.value) return;
  catalogCancellingOperationId.value = operation.operationId;
  try {
    await props.store.cancelCatalogInstall(operation.operationId);
  } catch {
    catalogCancellingOperationId.value = null;
  }
}

function openBatchProgress() {
  batchOpen.value = true;
}

function closeBatchModal() {
  batchOpen.value = false;
}

function openCatalogApp() {
  const app = selectedCatalog.value;
  if (app?.installedVersion && app.enabled) emit('open', `plugin:${app.appId}`);
}

async function toggleSelected() {
  if (batchRunning.value || props.store.developerBusy.value) return;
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
  if (batchRunning.value || props.store.developerBusy.value) return;
  const app = selectedInstalled.value;
  if (!app || app.source !== 'plugin') return;
  try {
    if (app.development) await props.store.stopDevelopment(app.id, true);
    else await props.store.uninstall(app.id, removeData);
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
  <section class="manager" @dragenter="dragPackage" @dragover="dragPackage" @drop="dropPackage">
    <div v-show="draggingPackage" class="package-drop">
      <strong>松开以校验 .atpkg 应用包</strong>
      <input type="file" title="拖入应用包" multiple tabindex="-1" aria-label="拖入应用包"
        @click.prevent="draggingPackage = false" @dragleave="draggingPackage = false" @change="inputPackage" />
    </div>
    <div v-if="dropProgress" class="package-check" role="status" aria-live="polite">
      <div class="package-check-card">
        <n-spin size="medium" />
        <strong>{{ readingPercent === null ? '正在校验应用包' : '正在读取应用包' }}</strong>
        <span class="package-filename">{{ dropProgress.name }} · {{ formatBytes(dropProgress.size) }}</span>
        <n-progress v-if="readingPercent !== null" type="line" color="var(--accent)" :percentage="readingPercent" :height="6" />
        <span v-else>校验通过后将显示安装确认窗口</span>
      </div>
    </div>
    <header class="manager-header">
      <div>
        <h2>应用管理</h2>
        <p role="status">{{ inspecting && !dropProgress ? '正在校验应用包…' : '发现官方应用并管理本机安装状态。' }}</p>
      </div>
      <div class="header-actions">
        <n-button v-if="store.developerMode.value" text type="primary" @click="emit('settings')">
          开发者模式 · 开
        </n-button>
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
        <n-button secondary :disabled="packageBusy" @click="choosePackage()">
          <template #icon>
            <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
              <path d="M12 3v12" />
              <path d="m7 10 5 5 5-5" />
              <path d="M5 21h14" />
            </svg>
          </template>
          安装本地应用包
        </n-button>
        <n-button v-if="store.developerMode.value" secondary :disabled="packageBusy"
          @click="choosePackage(true)">导入开发包</n-button>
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
        <n-button v-if="batchState" size="small" type="primary" secondary @click="openBatchProgress">
          查看进度
        </n-button>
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
            <div v-if="selectedOperationCancellable" class="operation-actions">
              <n-button
                size="small"
                secondary
                type="error"
                :loading="catalogCancelling"
                :disabled="catalogCancelling"
                @click="cancelSelectedCatalogOperation"
              >{{ catalogCancelling ? '正在安全取消' : catalogOperationMode === 'update' ? '取消升级' : '取消安装' }}</n-button>
            </div>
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
                <span class="app-id">{{ app.version }} · {{ manifestId(app.id) }}</span>
              </span>
              <span class="row-meta">
                <n-tag size="small" :type="app.development ? 'warning' : 'default'" :bordered="false">{{ app.development ? 'DEV' : app.source === 'builtin' ? '内置' : app.keyId === 'attool-p0-test' ? '旧测试包' : '正式' }}</n-tag>
                <span
                  :class="['state-dot', { off: !app.enabled || app.nativeServiceStatus?.state === 'unavailable' }]"
                >
                  {{ !app.enabled ? '停用' : app.nativeServiceStatus?.state === 'unavailable' ? '服务不可用' : '启用' }}
                </span>
              </span>
            </button>
          </div>
        </aside>

        <article class="detail" :class="{ 'dev-detail': selectedInstalled.development }">
          <div class="detail-title">
            <span class="detail-glyph">{{ selectedInstalled.name.slice(0, 1).toUpperCase() }}</span>
            <div>
              <h3>{{ selectedInstalled.name }} <n-tag v-if="selectedInstalled.development" type="warning" size="small">DEV</n-tag></h3>
              <p>{{ selectedInstalled.description }}</p>
            </div>
            <n-tag :type="selectedInstalled.enabled && (!developerStatus || developerStatus === '运行中') ? 'success' : 'default'" :bordered="false">
              {{ developerStatus || (selectedInstalled.enabled ? '已启用' : '已停用') }}
            </n-tag>
          </div>

          <dl class="metadata">
            <div><dt>应用 ID</dt><dd class="mono">{{ manifestId(selectedInstalled.id) }}</dd></div>
            <div><dt>来源</dt><dd>{{ selectedInstalled.development ? '本地开发包' : selectedInstalled.source === 'builtin' ? '平台内置' : selectedInstalled.keyId === 'attool-p0-test' ? '旧测试包，请重新导入' : '正式签名包' }}</dd></div>
            <div><dt>版本</dt><dd class="mono">{{ selectedInstalled.version }}</dd></div>
            <div><dt>发布者</dt><dd>{{ selectedInstalled.publisher }}</dd></div>
            <template v-if="selectedInstalled.development">
              <div><dt>测试签名</dt><dd class="mono">{{ selectedInstalled.keyId }}</dd></div>
              <div><dt>包摘要 · SHA-256</dt><dd class="mono" :title="selectedInstalled.development.digest">{{ selectedInstalled.development.digest.slice(0, 12) }}…{{ selectedInstalled.development.digest.slice(-8) }}</dd></div>
            </template>
            <div v-if="selectedInstalled.installedAt && !selectedInstalled.development"><dt>安装时间</dt><dd>{{ new Date(selectedInstalled.installedAt).toLocaleString() }}</dd></div>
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

          <p v-if="selectedInstalled.development" class="dev-hint">手动打开，不注册全局快捷键。关闭页面后后台服务可继续运行。</p>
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
              {{ selectedInstalled.development ? '打开开发版' : '打开' }}
            </n-button>
            <template v-if="selectedInstalled.development">
              <n-button v-if="selectedInstalled.nativeServiceStatus && selectedInstalled.nativeServiceStatus.state !== 'disconnected'"
                :loading="store.developerBusy.value" secondary @click="stopDev">停止</n-button>
              <n-button secondary :loading="store.developerBusy.value" :disabled="packageBusy" @click="choosePackage(true)">重新导入</n-button>
              <n-button type="error" secondary :disabled="batchRunning || store.developerBusy.value" @click="requestUninstall">卸载开发版</n-button>
            </template>
            <template v-else-if="selectedInstalled.source === 'plugin'">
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
            <strong class="mono">{{ manifestId(record.appId) }}{{ developmentIdentity(record.appId) ? ' DEV' : '' }}</strong>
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
      @ready="completeCatalogInstall"
      @failed="failCatalogInstall"
    />

    <n-modal
      v-model:show="batchOpen"
      preset="card"
      :title="batchDisplayMode === 'install' ? '一键安装官方应用' : '一键升级官方应用'"
      class="install-modal"
      :mask-closable="true"
      :close-on-esc="true"
      :closable="true"
    >
      <div class="batch-overview">
        <n-checkbox v-if="batchMode === 'install' && !batchState" v-model:checked="batchIncludeUpgrades">
          同时升级已有更新的应用
        </n-checkbox>
        <p v-if="!batchState">按列表顺序逐个执行，单个应用失败后继续处理其余应用。</p>
        <template v-else>
          <strong>{{ batchRunning ? batchCancelling ? '正在安全结束批次' : `已处理 ${batchSummary.completed} / ${batchSummary.total}` : '批量操作完成' }}</strong>
          <n-progress type="line" color="var(--accent)" :show-indicator="false" :percentage="batchSummary.total ? Math.round(batchSummary.completed / batchSummary.total * 100) : 100" />
          <p aria-live="polite">成功 {{ batchSummary.succeeded }} · 失败 {{ batchSummary.failed }} · 已取消 {{ batchSummary.cancelled }} · 跳过 {{ batchSummary.skipped }}</p>
        </template>
        <div v-if="batchRunning && batchActiveItem" class="batch-current" role="status">
          <strong>{{ batchActiveItem.name }}</strong>
          <span>{{ batchCleanup ? '等待清理完成' : batchCancelling ? '正在等待安全取消' : batchOperation ? operationStageLabel(batchOperation.stage) : '正在开始' }}</span>
          <span v-if="batchOperation?.stage === 'download'" class="mono">
            {{ formatBytes(batchOperation.downloadedBytes) }} / {{ formatBytes(batchOperation.totalBytes) }}
          </span>
        </div>
        <n-alert v-if="batchCleanup" type="error" :bordered="false" role="alert">
          <strong class="mono">{{ batchCleanup.error.code }}</strong> · {{ batchCleanup.error.message }}
          <p>清理尚未完成，批量操作已暂停。请重试清理后继续。</p>
          <n-button size="small" :loading="batchSettling" :disabled="batchSettling" @click="batchController.retryCleanup">重试清理</n-button>
        </n-alert>
      </div>
      <div class="batch-list">
        <n-empty v-if="!batchDisplayState.items.length" :description="batchDisplayState.skipped.length ? '没有可执行的应用' : batchMode === 'install' ? '没有待安装的应用' : '所有已安装应用均为最新版本'" />
        <section v-for="item in batchDisplayState.items" :key="item.appId" class="batch-item">
          <div class="batch-item-heading">
            <strong>{{ item.name }}</strong>
            <n-tag v-if="batchState" size="small" :bordered="false" :type="item.status === 'failed' ? 'error' : item.status === 'succeeded' ? 'success' : item.status === 'cancelled' ? 'warning' : 'default'">
              {{ { pending: '等待中', running: '处理中', succeeded: '成功', failed: '失败', cancelled: '已取消' }[item.status] }}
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
          <n-button @click="closeBatchModal">{{ batchRunning ? '后台运行' : batchState ? '关闭' : '取消' }}</n-button>
          <n-button
            v-if="batchRunning"
            secondary
            type="error"
            :loading="batchCancelling"
            :disabled="batchCancelling"
            @click="batchController.cancel"
          >{{ batchCancelling ? '正在安全结束' : '取消批次' }}</n-button>
          <n-button
            v-else-if="!batchState"
            type="primary"
            :disabled="batchActionsUnavailable || !batchPermissionsConfirmed || !batchPlan.items.length"
            @click="startBatch"
          >确认并开始 ({{ batchPlan.items.length }})</n-button>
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
            v-if="selectedOperationCancellable"
            secondary
            type="error"
            :loading="catalogCancelling"
            :disabled="catalogCancelling"
            @click="cancelSelectedCatalogOperation"
          >{{ catalogCancelling ? '正在安全取消' : catalogOperationMode === 'update' ? '取消升级' : '取消安装' }}</n-button>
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

    <n-modal v-model:show="previewOpen" preset="card" :title="devPreview ? (replacingDev ? '确认替换开发版' : '确认安装开发版') : '确认安装应用'" class="install-modal" :mask-closable="!installing" :closable="!installing" :close-on-esc="!installing"
      :content-style="{ maxHeight: 'calc(92vh - 130px)', overflow: 'auto' }">
      <template v-if="preview">
        <div class="package-heading"><strong>{{ applicationDisplayName(preview) }}</strong><span class="mono">{{ preview.version }}</span></div>
        <dl class="preview-grid">
          <div><dt>应用 ID</dt><dd class="mono">{{ preview.appId }}</dd></div>
          <template v-if="devPreview">
            <div><dt>本地文件</dt><dd class="mono">{{ installPath }}</dd></div>
            <div><dt>SHA-256</dt><dd class="mono">{{ devPreview.digest }}</dd></div>
            <div><dt>原生服务</dt><dd class="mono">{{ preview.nativeService?.entry ?? '无' }}</dd></div>
          </template>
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
        <template v-if="devPreview">
          <n-alert type="warning" :bordered="false">
            测试签名只能校验完整性，无法证明发布者身份。原生程序以当前系统用户权限运行，可访问测试目录外的文件。
            {{ replacingDev ? '将停止并替换已有开发版，保留测试数据。' : '将使用独立测试数据。' }}正式版保持不变，安装后需手动打开。
          </n-alert>
          <n-checkbox class="dev-consent" v-model:checked="devTrusted" :disabled="installing">我信任此构建并了解运行权限</n-checkbox>
        </template>
        <n-alert v-if="installing" type="info" :bordered="false">正在执行 staging、入口健康检查与原子激活</n-alert>
      </template>
      <template #footer>
        <div class="modal-actions">
          <n-button :disabled="installing" @click="previewOpen = false">取消</n-button>
          <n-button type="primary" :disabled="!localPermissionsConfirmed" :loading="installing" @click="confirmInstall">{{ devPreview ? (replacingDev ? '替换开发版' : '安装开发版') : '安装' }}</n-button>
        </div>
      </template>
    </n-modal>

    <n-modal v-model:show="uninstallOpen" preset="card" title="卸载应用" class="confirm-modal">
      <p v-if="selectedInstalled?.development">将停止并卸载 {{ selectedInstalled.name }} 开发版，保留测试数据。正式版不受影响。</p>
      <p v-else>将移除应用程序包和导航入口。用户数据默认保留，可供以后重装或独立应用继续使用。</p>
      <n-checkbox v-if="!selectedInstalled?.development" v-model:checked="deleteData">同时删除用户数据</n-checkbox>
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
.manager { position: relative; height: 100%; min-height: 0; display: flex; flex-direction: column; gap: 12px; overflow: hidden; }
.package-drop, .package-check {
  position: absolute;
  inset: 0;
  z-index: 10;
  display: grid;
  place-items: center;
}
.package-check {
  background: color-mix(in srgb, var(--bg-base) 70%, transparent);
}
.package-check-card {
  display: grid;
  justify-items: center;
  gap: 12px;
  width: min(400px, 90%);
  padding: 24px;
  text-align: center;
  border: 1px solid var(--line-strong);
  border-radius: var(--radius-lg);
  background: var(--bg-overlay);
  box-shadow: var(--shadow-pop);
  font-size: var(--fs-sm);
  color: var(--text-muted);
}
.package-check-card :deep(.n-progress-graph-line-fill) { transition: none !important; }
.package-check-card strong { color: var(--text); font-size: var(--fs-lg); }
.package-filename { overflow-wrap: anywhere; color: var(--text); }
.package-drop {
  border: 2px dashed var(--accent);
  border-radius: var(--radius-md);
  color: var(--accent);
  font-size: var(--fs-lg);
  background: color-mix(in srgb, var(--bg-overlay) 94%, transparent);
}
.package-drop input { position: absolute; inset: 0; width: 100%; height: 100%; opacity: 0; }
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
.detail-title > div:first-of-type { flex: 1; min-width: 0; }
.dev-detail .metadata > div { padding: 6px 10px; }
.dev-detail .metadata { margin: 10px 0; }
.dev-hint { margin: 0; color: var(--text-muted); font-size: var(--fs-xs); }
.dev-consent { margin-top: 12px; }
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
.operation-state .operation-actions { justify-content: flex-end; }
.modal-operation { margin-top: 16px; }
.actions { margin-top: 20px; flex-wrap: wrap; }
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
