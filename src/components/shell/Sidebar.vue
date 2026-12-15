<script setup lang="ts">
import { computed, onMounted, ref } from 'vue';
import { getVersion } from '@tauri-apps/api/app';
import BrandMark from './BrandMark.vue';
import ToolIcon from './ToolIcon.vue';
import SettingsIcon from './SettingsIcon.vue';
import Kbd from '../ui/Kbd.vue';
import type { Tool, ToolGroup } from '../../types/tool';

const props = defineProps<{
  tools: Tool[];
  activeId: string | null;
  collapsed: boolean;
  theme: 'dark' | 'light';
  navigationLocked?: boolean;
}>();

const appVersion = ref('');
onMounted(async () => {
  try {
    appVersion.value = await getVersion();
  } catch {
    appVersion.value = '';
  }
});

const emit = defineEmits<{
  select: [id: string];
  toggle: [];
  brand: [];
  search: [];
  themeToggle: [];
  settingsToggle: [];
}>();

const GROUP_ORDER: ToolGroup[] = ['platform', 'download', 'edit', 'network', 'utility', 'development'];
const GROUP_LABEL: Record<ToolGroup, string> = {
  platform: '平台',
  download: '下载',
  edit: '编辑',
  network: '网络',
  utility: '实用',
  development: '开发'
};

const grouped = computed(() => {
  return GROUP_ORDER.map((g) => ({
    key: g,
    label: GROUP_LABEL[g],
    items: props.tools.filter((t) => t.group === g)
  })).filter((section) => section.items.length > 0);
});
</script>

<template>
  <aside class="sidebar" :class="{ collapsed }">
    <button class="brand-row" type="button" :disabled="navigationLocked" @click="emit('brand')">
      <BrandMark />
      <span class="brand-name">AT Tool</span>
    </button>

    <button class="search" type="button" :disabled="navigationLocked" @click="emit('search')">
      <span class="ico"></span>
      <span class="label">搜索工具</span>
      <Kbd>⌘K</Kbd>
    </button>

    <div class="nav">
      <div v-for="section in grouped" :key="section.key" class="group">
        <div class="group-label">{{ section.label }}</div>
        <button
          v-for="tool in section.items"
          :key="tool.id"
          type="button"
          class="item"
          :class="{ active: tool.id === activeId, dim: tool.status === 'soon' }"
          :disabled="navigationLocked || tool.status === 'soon'"
          :title="tool.name"
          @click="tool.status === 'ready' && emit('select', tool.id)"
        >
          <ToolIcon :name="tool.icon" />
          <span class="label">{{ tool.name }}</span>
          <span v-if="tool.status === 'soon'" class="pill">Soon</span>
        </button>
      </div>
    </div>

    <div class="foot">
      <span class="ver">{{ appVersion ? `v${appVersion}` : '' }}</span>
      <button
        class="settings-toggle"
        type="button"
        title="设置"
        @click="emit('settingsToggle')"
      >
        <SettingsIcon />
      </button>
      <button
        class="theme-toggle"
        type="button"
        :title="theme === 'dark' ? '切换到亮色' : '切换到暗色'"
        @click="emit('themeToggle')"
      >
        <svg v-if="theme === 'dark'" viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <circle cx="12" cy="12" r="4" />
          <line x1="12" y1="2" x2="12" y2="5" />
          <line x1="12" y1="19" x2="12" y2="22" />
          <line x1="4.22" y1="4.22" x2="6.34" y2="6.34" />
          <line x1="17.66" y1="17.66" x2="19.78" y2="19.78" />
          <line x1="2" y1="12" x2="5" y2="12" />
          <line x1="19" y1="12" x2="22" y2="12" />
          <line x1="4.22" y1="19.78" x2="6.34" y2="17.66" />
          <line x1="17.66" y1="6.34" x2="19.78" y2="4.22" />
        </svg>
        <svg v-else viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z" />
        </svg>
      </button>
      <button class="toggle" type="button" :title="collapsed ? '展开' : '折叠'" @click="emit('toggle')">
        {{ collapsed ? '›' : '‹' }}
      </button>
    </div>
  </aside>
</template>

<style scoped>
.sidebar {
  width: 220px;
  flex-shrink: 0;
  display: flex;
  flex-direction: column;
  background: var(--bg-elevated);
  border-right: 1px solid var(--line);
  transition: width var(--motion-mid);
  overflow: hidden;
}

.sidebar.collapsed { width: 56px; }

.brand-row {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 14px;
  border: 0;
  background: transparent;
  border-bottom: 1px solid var(--line);
  cursor: pointer;
  text-align: left;
  color: var(--text);
}
.brand-name {
  font-size: var(--fs-md);
  font-weight: 600;
  letter-spacing: -0.012em;
  white-space: nowrap;
  overflow: hidden;
}
.sidebar.collapsed .brand-name { display: none; }
.sidebar.collapsed .brand-row { justify-content: center; padding: 14px 0; }

.search {
  display: flex;
  align-items: center;
  gap: 8px;
  margin: 10px 10px 6px;
  padding: 6px 9px;
  border: 1px solid var(--line);
  border-radius: var(--radius);
  background: var(--bg-elev-2);
  color: var(--text-muted);
  font-size: var(--fs-xs);
  cursor: pointer;
}
.search .ico {
  width: 12px; height: 12px;
  border: 1.5px solid currentColor;
  border-radius: 50%;
  position: relative;
}
.search .ico::after {
  content: "";
  position: absolute;
  width: 4px; height: 1.5px;
  background: currentColor;
  bottom: -2px; right: -3px;
  transform: rotate(45deg);
}
.search .label { flex: 1; text-align: left; }
.sidebar.collapsed .search { display: none; }

.nav {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  padding: 8px 0;
}
.group + .group { margin-top: 6px; }
.group-label {
  padding: 8px 16px 4px;
  font-size: 10.5px;
  font-weight: 600;
  color: var(--text-faint);
  letter-spacing: 0.08em;
  text-transform: uppercase;
}
.sidebar.collapsed .group-label { display: none; }

.item {
  display: flex;
  align-items: center;
  gap: 10px;
  margin: 1px 8px;
  padding: 6px 8px;
  border: 0;
  border-radius: var(--radius);
  background: transparent;
  color: var(--text);
  font-size: var(--fs-sm);
  cursor: pointer;
  text-align: left;
}
.item:hover:not(:disabled) { background: var(--bg-elev-2); }
.item:disabled { cursor: not-allowed; }
.item.active {
  background: var(--accent-soft);
  color: var(--accent);
}
.item :deep(.tool-icon) { color: var(--text-muted); }
.item.active :deep(.tool-icon) { color: var(--accent); }
.item.dim { color: var(--text-muted); }
.item .label {
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  flex: 1;
}
.item .pill {
  margin-left: auto;
  background: var(--line-strong);
  color: var(--text-muted);
  font-size: 10px;
  padding: 1px 6px;
  border-radius: var(--radius-pill);
  flex-shrink: 0;
}
.sidebar.collapsed .item { justify-content: center; padding: 7px; margin: 1px 4px; }
.sidebar.collapsed .item .label,
.sidebar.collapsed .item .pill { display: none; }

.foot {
  margin-top: auto;
  padding: 10px;
  border-top: 1px solid var(--line);
  display: flex;
  align-items: center;
  gap: 10px;
  color: var(--text-muted);
  font-size: var(--fs-xxs);
}
.sidebar.collapsed .foot .ver { display: none; }
.sidebar.collapsed .foot { justify-content: center; }

.toggle,
.theme-toggle,
.settings-toggle {
  width: 22px; height: 22px;
  display: grid;
  place-items: center;
  border: 0;
  border-radius: var(--radius-sm);
  background: var(--bg-elev-2);
  color: var(--text-muted);
  cursor: pointer;
  font-size: 13px;
  line-height: 1;
}
.toggle { margin-left: auto; }
.toggle:hover,
.theme-toggle:hover,
.settings-toggle:hover { color: var(--text); }
.sidebar.collapsed .theme-toggle,
.sidebar.collapsed .settings-toggle { display: none; }
</style>
