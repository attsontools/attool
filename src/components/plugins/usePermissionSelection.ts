import { computed, type Ref } from 'vue';
import { permissionConfirmationComplete } from './catalogMerge';

export function usePermissionSelection(permissions: () => string[], selected: Ref<string[]>) {
  const allSelected = computed(() =>
    permissions().length > 0 && permissionConfirmationComplete(permissions(), selected.value)
  );
  const indeterminate = computed(() =>
    !allSelected.value && permissions().some((permission) => selected.value.includes(permission))
  );

  function selectAll(checked: boolean) {
    selected.value = checked ? [...permissions()] : [];
  }

  return { allSelected, indeterminate, selectAll };
}
