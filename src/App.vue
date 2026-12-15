<script setup lang="ts">
import { computed, defineAsyncComponent, onMounted, onUnmounted, ref } from 'vue';
import {
  NConfigProvider,
  NMessageProvider,
  darkTheme
} from 'naive-ui';
import { darkOverrides, lightOverrides } from './theme';
import AppShell from './components/shell/AppShell.vue';
import Dashboard from './components/shell/Dashboard.vue';
import CommandPalette from './components/shell/CommandPalette.vue';
import { useCommandPalette } from './composables/useCommandPalette';
import { useSidebarState } from './composables/useSidebarState';
import { useLastTool } from './composables/useLastTool';
import { useTheme } from './composables/useTheme';
import { usePluginStore } from './composables/usePluginStore';
import { createCatalogBatchController } from './composables/useCatalogBatchController';
import { builtinTools } from './builtinTools';
import UpdateBanner from './components/shell/UpdateBanner.vue';
import SettingsModal from './components/shell/SettingsModal.vue';
import { useUpdater } from './composables/useUpdater';
import { useUpdaterPrefs } from './composables/useUpdaterPrefs';
import type { Tool } from './types/tool';
import { createAppActivationCoordinator } from './components/plugins/appActivation';
import PluginInstallProbe from './components/plugins/PluginInstallProbe.vue';
import type { CatalogDownloadSettings, PluginCommandError } from './components/plugins/types';
const ApplicationManager = defineAsyncComponent(
  () => import('./components/plugins/ApplicationManager.vue')
);
const PluginFrame = defineAsyncComponent(() => import('./components/plugins/PluginFrame.vue'));
const PluginAuxiliaryWindow = defineAsyncComponent(
  () => import('./components/plugins/PluginAuxiliaryWindow.vue')
);

const pluginAuxiliaryIdentity = (() => {
  const query = new URLSearchParams(window.location.search);
  const appId = query.get('pluginAppId');
  const windowId = query.get('pluginWindowId');
  return appId && windowId ? { appId, windowId } : null;
})();
const isPluginAuxiliaryWindow = pluginAuxiliaryIdentity !== null;

const { collapsed: sidebarCollapsed, toggle: toggleSidebar } = useSidebarState();
const { lastToolId, remember: rememberLastTool } = useLastTool();
const { theme, toggle: toggleTheme } = useTheme();
const pluginStore = usePluginStore();
const catalogBatch = createCatalogBatchController(pluginStore);
const appActivation = createAppActivationCoordinator({
  resolveTarget(appId) {
    if (appId.startsWith('dev_')) return { installed: false, enabled: false, available: false };
    const app = pluginStore.apps.value.find((candidate) => candidate.appId === appId);
    if (!app) return { installed: false, enabled: false, available: false };
    const serviceStatus = pluginStore.nativeServiceStatuses.value.get(appId);
    return {
      installed: true,
      enabled: app.enabled,
      available: app.enabled && Boolean(app.entry) && serviceStatus?.state !== 'unavailable'
    };
  },
  navigate: (toolId) => selectTool(toolId)
});
const tools = computed<Tool[]>(() =>
  [...builtinTools, ...pluginStore.navigationTools.value]
);
const {
  open: paletteOpen,
  query: paletteQuery,
  results: paletteResults,
  show: showPalette,
  hide: hidePalette
} = useCommandPalette({
  tools: () => tools.value,
  onOpenTool: (id) => selectTool(id)
});
function onPaletteOpen(v: boolean) {
  v ? openSearch() : hidePalette();
}
function onPaletteQuery(v: string) {
  paletteQuery.value = v;
}
const { state: updaterState, check: updaterCheck, install: updaterInstall, relaunch: updaterRelaunch, dismiss: updaterDismiss } = useUpdater();
const { autoCheck: updaterAutoCheck, setAutoCheck: updaterSetAutoCheck, skipVersion: updaterSkipVersion, shouldSkip: updaterShouldSkip } = useUpdaterPrefs();
const settingsOpen = ref(false);
const catalogSettingsError = ref<PluginCommandError | null>(null);
const naiveTheme = computed(() => (theme.value === 'dark' ? darkTheme : null));
const naiveOverrides = computed(() => (theme.value === 'dark' ? darkOverrides : lightOverrides));
const initialToolId = (() => {
  const id = lastToolId.value;
  if (!id) return null;
  const t = tools.value.find((x) => x.id === id);
  return t && t.status === 'ready' ? id : null;
})();
const selectedToolId = ref<string | null>(initialToolId);

onMounted(() => {
  if (isPluginAuxiliaryWindow) return;

  void pluginStore.load().then(() => {
    if (!selectedToolId.value && lastToolId.value?.startsWith('plugin:')) {
      selectTool(lastToolId.value);
    }
  });

  window.addEventListener('keydown', handleHotkey);

  if (updaterAutoCheck.value) {
    setTimeout(() => runUpdateCheck('auto'), 5000);
  }
});

function handleHotkey(event: KeyboardEvent) {
  const meta = event.metaKey || event.ctrlKey;
  if (!meta) return;

  if (event.key === '\\') {
    event.preventDefault();
    toggleSidebar();
  } else if (event.key === 'k' || event.key === 'K') {
    event.preventDefault();
    openSearch();
  }
}

onUnmounted(() => {
  window.removeEventListener('keydown', handleHotkey);
});

const selectedTool = computed(() =>
  tools.value.find((tool) => tool.id === selectedToolId.value) ?? null
);
const selectedPlugin = computed(() => {
  const appId = selectedTool.value?.pluginAppId;
  return appId ? pluginStore.apps.value.find((app) => app.appId === appId) ?? null : null;
});

function selectTool(id: string) {
  const tool = tools.value.find((t) => t.id === id);
  if (!tool || tool.status !== 'ready') return;
  selectedToolId.value = id;
  rememberLastTool(id);
}

function goHome() {
  selectedToolId.value = null;
}

function openSearch() {
  showPalette();
}

function handleSkip() {
  if (updaterState.value.available) {
    updaterSkipVersion(updaterState.value.available.version);
  }
  updaterDismiss();
}
async function setDeveloperMode(enabled: boolean) {
  try {
    await pluginStore.setDeveloperMode(enabled);
    if (!enabled && selectedToolId.value?.startsWith('plugin:dev_')) selectTool('app-management');
  } catch {
    return;
  }
}

function openSettings() {
  pluginStore.developerError.value = null;
  catalogSettingsError.value = null;
  settingsOpen.value = true;
}
async function updateCatalogDownloadSettings(settings: CatalogDownloadSettings) {
  catalogSettingsError.value = null;
  try {
    await pluginStore.updateCatalogDownloadSettings(settings);
  } catch {
    catalogSettingsError.value = pluginStore.catalogError.value;
  }
}
async function runUpdateCheck(trigger: 'auto' | 'manual') {
  await updaterCheck(trigger);
  if (updaterState.value.status === 'available' &&
      updaterShouldSkip(updaterState.value.available?.version ?? '')) {
    updaterDismiss();
  }
}
function handleSettingsCheck() {
  runUpdateCheck('manual');
}
</script>

<template>
  <n-config-provider :theme="naiveTheme" :theme-overrides="naiveOverrides">
    <n-message-provider>
      <PluginAuxiliaryWindow
        v-if="pluginAuxiliaryIdentity"
        :app-id="pluginAuxiliaryIdentity.appId"
        :window-id="pluginAuxiliaryIdentity.windowId"
      />
      <AppShell
        v-else
        :tools="tools"
        :active-id="selectedToolId"
        :collapsed="sidebarCollapsed"
        :plugin-workspace="selectedTool?.source === 'plugin'"
        :theme="theme"
        @select="selectTool"
        @toggle="toggleSidebar"
        @brand="goHome"
        @search="openSearch"
        @theme-toggle="toggleTheme"
        @settings-toggle="openSettings"
      >
        <template #banner>
          <UpdateBanner
            :state="updaterState"
            @install="updaterInstall"
            @skip="handleSkip"
            @relaunch="updaterRelaunch"
            @dismiss="updaterDismiss"
          />
        </template>
        <Dashboard
          v-if="!selectedTool"
          :tools="tools"
          :last-tool-id="lastToolId"
          @open="selectTool"
        />

        <template v-else-if="selectedTool.id === 'app-management'">
          <ApplicationManager
            :builtin-tools="builtinTools"
            :store="pluginStore"
            :batch-controller="catalogBatch"
            @open="selectTool"
            @settings="openSettings"
          />
        </template>

        <template v-else-if="selectedTool.source === 'plugin' && selectedPlugin">
          <PluginFrame
            :key="`${selectedPlugin.appId}:${selectedPlugin.version}`"
            :app="selectedPlugin"
            :theme="theme"
            :activate-app="appActivation.accept"
            :register-app-activation-target="appActivation.registerTarget"
            @version-state="pluginStore.replaceInstalled"
          />
        </template>
      </AppShell>

      <PluginInstallProbe
        v-if="!isPluginAuxiliaryWindow && catalogBatch.probeOperation.value"
        :key="catalogBatch.probeOperation.value.operationId"
        :operation="catalogBatch.probeOperation.value"
        @ready="catalogBatch.handleProbeReady"
        @failed="catalogBatch.handleProbeFailed"
      />

      <CommandPalette
        :open="paletteOpen"
        :query="paletteQuery"
        :results="paletteResults"
        @update:open="onPaletteOpen"
        @update:query="onPaletteQuery"
      />

      <SettingsModal
        v-model:show="settingsOpen"
        :state="updaterState"
        :auto-check="updaterAutoCheck"
        :developer-mode="pluginStore.developerMode.value"
        :developer-busy="pluginStore.developerBusy.value"
        :developer-error="pluginStore.developerError.value"
        @update:developer-mode="setDeveloperMode"
        :catalog-download-settings="pluginStore.catalogDownloadSettings.value"
        :catalog-download-settings-loading="pluginStore.catalogDownloadSettingsLoading.value"
        :catalog-download-error="catalogSettingsError"
        @check="handleSettingsCheck"
        @install="updaterInstall"
        @relaunch="updaterRelaunch"
        @update:auto-check="updaterSetAutoCheck"
        @update:catalog-download-settings="updateCatalogDownloadSettings"
      />
    </n-message-provider>
  </n-config-provider>
</template>
