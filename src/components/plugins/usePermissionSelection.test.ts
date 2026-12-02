import { ref } from 'vue';
import { describe, expect, it } from 'vitest';

import { usePermissionSelection } from './usePermissionSelection';

describe('usePermissionSelection', () => {
  it('selects and clears exactly the displayed permissions', () => {
    const permissions = ref(['host.theme.read', 'host.image.capture']);
    const selected = ref<string[]>([]);
    const state = usePermissionSelection(() => permissions.value, selected);

    expect(state.allSelected.value).toBe(false);
    expect(state.indeterminate.value).toBe(false);
    state.selectAll(true);
    expect(selected.value).toEqual(permissions.value);
    expect(selected.value).not.toBe(permissions.value);
    expect(state.allSelected.value).toBe(true);
    state.selectAll(false);
    expect(selected.value).toEqual([]);
    expect(state.allSelected.value).toBe(false);
  });

  it('tracks individual selection and deselection with a mixed state', () => {
    const selected = ref(['host.theme.read']);
    const state = usePermissionSelection(() => ['host.theme.read', 'host.image.capture'], selected);

    expect(state.indeterminate.value).toBe(true);
    expect(state.allSelected.value).toBe(false);
    selected.value.push('host.image.capture');
    expect(state.allSelected.value).toBe(true);
    expect(state.indeterminate.value).toBe(false);
    selected.value.splice(0, 1);
    expect(state.indeterminate.value).toBe(true);
  });

  it('uses the current added permissions when switching to an upgrade', () => {
    const permissions = ref(['host.theme.read', 'host.image.capture']);
    const selected = ref<string[]>([]);
    const state = usePermissionSelection(() => permissions.value, selected);

    state.selectAll(true);
    permissions.value = ['host.ui.shortcuts'];
    expect(state.allSelected.value).toBe(false);
    expect(state.indeterminate.value).toBe(false);
    state.selectAll(true);
    expect(selected.value).toEqual(['host.ui.shortcuts']);
  });

  it('does not treat stale or extra grants as full consent', () => {
    const selected = ref(['host.theme.read', 'host.image.capture']);
    const state = usePermissionSelection(() => ['host.theme.read'], selected);

    expect(state.allSelected.value).toBe(false);
    state.selectAll(true);
    expect(selected.value).toEqual(['host.theme.read']);
    expect(state.allSelected.value).toBe(true);
  });

  it('has no checked or mixed state when no permissions are requested', () => {
    const selected = ref<string[]>([]);
    const state = usePermissionSelection(() => [], selected);

    expect(state.allSelected.value).toBe(false);
    expect(state.indeterminate.value).toBe(false);
  });
});
