<script setup lang="ts">
import { NCheckbox, NCheckboxGroup } from 'naive-ui';

import { permissionDescription } from './permissionDescription';
import { usePermissionSelection } from './usePermissionSelection';

const props = defineProps<{
  permissions: string[];
  disabled?: boolean;
}>();
const selected = defineModel<string[]>({ required: true });
const { allSelected, indeterminate, selectAll } = usePermissionSelection(
  () => props.permissions,
  selected
);
</script>

<template>
  <div v-if="permissions.length" class="permission-consent">
    <n-checkbox
      :checked="allSelected"
      :indeterminate="indeterminate"
      :disabled="disabled"
      @update:checked="selectAll"
    >全选</n-checkbox>
    <n-checkbox-group v-model:value="selected" :disabled="disabled" class="permission-checks">
      <n-checkbox v-for="permission in permissions" :key="permission" :value="permission" class="permission-check">
        <span class="permission-disclosure">
          <span class="mono">{{ permission }}</span>
          <span>{{ permissionDescription(permission) }}</span>
        </span>
      </n-checkbox>
    </n-checkbox-group>
  </div>
</template>

<style scoped>
.permission-consent, .permission-checks { display: grid; gap: 8px; }
.permission-check { min-width: 0; }
.permission-disclosure { display: grid; min-width: 0; gap: 2px; }
.permission-disclosure > span:last-child { color: var(--text-muted); font-size: var(--fs-xxs); line-height: 1.5; }
</style>
