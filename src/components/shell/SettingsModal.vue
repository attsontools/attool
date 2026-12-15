<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue';
import { NAlert, NButton, NInput, NModal, NSelect, NTooltip } from 'naive-ui';
import { getVersion } from '@tauri-apps/api/app';
import type { UpdaterState } from '../../composables/useUpdater';
import type {
  CatalogDownloadMode,
  CatalogDownloadSettings,
  PluginCommandError
} from '../plugins/types';

const showDeveloperHelp = ref(false);

const props = defineProps<{
  show: boolean;
  state: UpdaterState;
  autoCheck: boolean;
  developerMode: boolean;
  developerBusy: boolean;
  developerError: PluginCommandError | null;
  catalogDownloadSettings: CatalogDownloadSettings;
  catalogDownloadSettingsLoading: boolean;
  catalogDownloadError: PluginCommandError | null;
}>();

const emit = defineEmits<{
  'update:show': [v: boolean];
  check: [];
  install: [];
  relaunch: [];
  'update:autoCheck': [v: boolean];
  'update:developerMode': [v: boolean];
  'update:catalogDownloadSettings': [settings: CatalogDownloadSettings];
}>();

const currentVersion = ref<string>('');
const catalogMode = ref<CatalogDownloadMode>('auto');
const acceleratorUrl = ref('');
const catalogDownloadExpanded = ref(false);
const catalogModeOptions = [
  { label: '自动（直连优先）', value: 'auto' },
  { label: '始终加速', value: 'accelerator' },
  { label: '关闭加速', value: 'direct' }
] satisfies Array<{ label: string; value: CatalogDownloadMode }>;

function resetCatalogDownloadDraft() {
  catalogMode.value = props.catalogDownloadSettings.mode;
  acceleratorUrl.value = props.catalogDownloadSettings.acceleratorUrl;
}

watch(() => props.show, (show) => {
  showDeveloperHelp.value = false;
  if (show) {
    resetCatalogDownloadDraft();
    catalogDownloadExpanded.value = false;
  }
});

watch(() => props.catalogDownloadSettings, () => {
  if (props.show) resetCatalogDownloadDraft();
}, { deep: true });

function saveCatalogDownloadSettings() {
  emit('update:catalogDownloadSettings', {
    mode: catalogMode.value,
    acceleratorUrl: acceleratorUrl.value.trim()
  });
}

onMounted(async () => {
  try {
    currentVersion.value = await getVersion();
  } catch {
    currentVersion.value = 'unknown';
  }
});

const latestText = computed(() => {
  switch (props.state.status) {
    case 'idle': return '未检查';
    case 'checking': return '检查中...';
    case 'up-to-date': return '已是最新版本';
    case 'available':
    case 'downloading':
    case 'verifying':
    case 'ready':
    case 'applying':
      return props.state.available?.version ? `v${props.state.available.version}` : '未知';
    case 'error': return '检查失败';
  }
});

const updateBusy = computed(() => (
  props.state.status === 'downloading'
  || props.state.status === 'verifying'
  || props.state.status === 'ready'
  || props.state.status === 'applying'
));

const showProxy = computed({
  get: () => props.show,
  set: (v) => emit('update:show', v)
});
</script>

<template>
  <n-modal v-model:show="showProxy" preset="card" title="设置" style="max-width: 480px">
    <section class="block">
      <h3>软件更新</h3>
      <div class="row">
        <span class="key">当前版本</span>
        <span class="val mono">v{{ currentVersion }}</span>
      </div>
      <div class="row">
        <span class="key">最新版本</span>
        <span class="val">{{ latestText }}</span>
      </div>
      <div v-if="state.status === 'error' && state.error" class="error-block">
        <span class="err-label">错误详情</span>
        <pre class="err-msg mono">{{ state.error }}</pre>
      </div>
      <div class="actions">
        <n-button
          :loading="state.status === 'checking'"
          :disabled="updateBusy"
          @click="emit('check')"
        >立即检查更新</n-button>
        <n-button
          v-if="state.status === 'available'"
          type="primary"
          @click="emit('install')"
        >下载并安装</n-button>
        <n-button
          v-else-if="state.status === 'downloading'"
          :loading="true"
          disabled
        >下载中 {{ state.downloadPercent ?? 0 }}%</n-button>
        <n-button
          v-else-if="state.status === 'verifying'"
          :loading="true"
          disabled
        >正在验证</n-button>
        <n-button
          v-else-if="state.status === 'ready'"
          type="primary"
          @click="emit('relaunch')"
        >立即重启</n-button>
        <n-button
          v-else-if="state.status === 'applying'"
          :loading="true"
          disabled
        >正在安装</n-button>
      </div>
      <label class="toggle-row">
        <input
          type="checkbox"
          :checked="autoCheck"
          @change="(e) => emit('update:autoCheck', (e.target as HTMLInputElement).checked)"
        />
        <span>启动时自动检查更新</span>
      </label>
    </section>
    <section class="block catalog-download-block">
      <button
        class="catalog-download-toggle"
        type="button"
        :aria-expanded="catalogDownloadExpanded"
        aria-controls="catalog-download-settings"
        @click="catalogDownloadExpanded = !catalogDownloadExpanded"
      >
        <span class="section-title">GitHub 下载</span>
        <svg
          class="catalog-download-chevron"
          :class="{ expanded: catalogDownloadExpanded }"
          viewBox="0 0 16 16"
          aria-hidden="true"
        >
          <path d="m4 6 4 4 4-4" />
        </svg>
      </button>
      <div
        v-show="catalogDownloadExpanded"
        id="catalog-download-settings"
        class="catalog-download-content"
      >
        <label class="field">
          <span>下载方式</span>
          <n-select
            v-model:value="catalogMode"
            :options="catalogModeOptions"
            :disabled="catalogDownloadSettingsLoading"
          />
        </label>
        <label class="field">
          <span>加速地址</span>
          <n-input
            v-model:value="acceleratorUrl"
            :disabled="catalogDownloadSettingsLoading"
            placeholder="https://gh-proxy.com"
          />
        </label>
        <n-alert v-if="catalogDownloadError" type="error" :bordered="false">
          <strong class="mono">{{ catalogDownloadError.code }}</strong>
          · {{ catalogDownloadError.message }}
        </n-alert>
        <div class="actions">
          <n-button
            type="primary"
            :loading="catalogDownloadSettingsLoading"
            :disabled="catalogDownloadSettingsLoading || !acceleratorUrl.trim()"
            @click="saveCatalogDownloadSettings"
          >保存下载设置</n-button>
        </div>
      </div>
    </section>
    <section class="block">
      <div class="developer-row">
        <label class="toggle-row">
          <input type="checkbox" :checked="developerMode" :disabled="developerBusy"
            @change="(event) => { (event.target as HTMLInputElement).checked = developerMode; emit('update:developerMode', !developerMode); }" />
          <span>开发者模式</span>
        </label>
        <n-tooltip trigger="manual" :show="showDeveloperHelp" placement="top" :style="{ maxWidth: '300px' }">
          <template #trigger>
            <button type="button" class="developer-help" aria-label="开发者模式说明"
              @mouseenter="showDeveloperHelp = true" @mouseleave="showDeveloperHelp = false"
              @focus="showDeveloperHelp = true" @blur="showDeveloperHelp = false"
              @keydown.esc.stop="showDeveloperHelp = false">
              <svg viewBox="0 0 20 20" width="16" height="16" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true">
                <circle cx="10" cy="10" r="8" />
                <path d="M10 5.8v5M10 14v.1" stroke-linecap="round" />
              </svg>
            </button>
          </template>
          从应用管理导入本地开发包，与正式版并存。关闭时将停止开发服务并关闭开发窗口，保留开发包和独立测试数据。
        </n-tooltip>
      </div>
      <n-alert v-if="developerMode" type="warning" :bordered="false">开发包中的原生程序以当前系统用户权限运行。请只导入信任的构建。</n-alert>
      <n-alert v-if="developerError" type="error" :bordered="false">{{ developerError.message }}</n-alert>
    </section>
  </n-modal>
</template>

<style scoped>
.block { display: grid; gap: 10px; }
.block + .block { margin-top: 20px; padding-top: 18px; border-top: 1px solid var(--line); }
.block h3,
.section-title {
  margin: 0 0 6px;
  font-size: var(--fs-xxs);
  color: var(--text-muted);
  text-transform: uppercase;
  letter-spacing: 0.08em;
  font-weight: 600;
}
.row {
  display: flex;
  justify-content: space-between;
  align-items: center;
  font-size: var(--fs-sm);
  padding: 4px 0;
  border-bottom: 1px solid var(--line);
}
.row .key { color: var(--text-muted); }
.row .val { color: var(--text); }
.row .val.mono { font-family: var(--font-mono); }

.actions {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
  padding-top: 4px;
}

.toggle-row {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: var(--fs-sm);
  cursor: pointer;
  padding-top: 6px;
}
.toggle-row input { cursor: pointer; }
.developer-row { display: flex; align-items: center; gap: 4px; }
.developer-row .toggle-row { padding-top: 0; }
.developer-help {
  display: grid;
  place-items: center;
  padding: 3px;
  border: none;
  background: transparent;
  color: var(--text-muted);
  cursor: help;
}
.developer-help:is(:hover, :focus-visible) { color: var(--accent); }
.field { display: grid; gap: 7px; color: var(--text-muted); font-size: var(--fs-sm); }
.field :deep(.n-input), .field :deep(.n-base-selection) { width: 100%; }
.catalog-download-block { min-width: 0; }
.catalog-download-toggle {
  display: flex;
  align-items: center;
  justify-content: space-between;
  width: 100%;
  padding: 0;
  border: 0;
  background: transparent;
  cursor: pointer;
  text-align: left;
}
.catalog-download-toggle .section-title { margin: 0; }
.catalog-download-toggle:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 4px;
  border-radius: var(--radius-sm);
}
.catalog-download-chevron {
  width: 16px;
  height: 16px;
  color: var(--text-faint);
  transition: transform var(--motion-mid), color var(--motion-fast);
}
.catalog-download-chevron path {
  fill: none;
  stroke: currentColor;
  stroke-width: 1.5;
  stroke-linecap: round;
  stroke-linejoin: round;
}
.catalog-download-chevron.expanded {
  transform: rotate(180deg);
  color: var(--text-muted);
}
.catalog-download-content {
  display: grid;
  gap: 10px;
  padding-top: 10px;
}

.error-block {
  display: grid;
  gap: 4px;
  padding: 8px 10px;
  background: color-mix(in srgb, var(--error, #ef4444) 10%, transparent);
  border: 1px solid color-mix(in srgb, var(--error, #ef4444) 30%, var(--line));
  border-radius: var(--radius-sm);
}
.err-label {
  font-size: var(--fs-xxs);
  color: var(--error, #ef4444);
}
.err-msg {
  margin: 0;
  font-size: var(--fs-xxs);
  color: var(--text);
  white-space: pre-wrap;
  word-break: break-word;
  max-height: 160px;
  overflow: auto;
}
.mono { font-family: var(--font-mono, ui-monospace, monospace); }
</style>
