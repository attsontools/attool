import type { ManagedCatalogApp } from './types';

export type BatchMode = 'install' | 'upgrade';

export interface CatalogBatchItem {
  appId: string;
  name: string;
  action: 'install' | 'update';
  fromVersion: string | null;
  toVersion: string;
  permissions: string[];
}

export interface CatalogBatchSkippedItem {
  appId: string;
  name: string;
  action: CatalogBatchItem['action'];
  reason: string;
}

export interface CatalogBatchPlan {
  items: CatalogBatchItem[];
  skipped: CatalogBatchSkippedItem[];
}

export interface CatalogBatchError {
  code: string;
  message: string;
}

export type CatalogBatchItemState = CatalogBatchItem & (
  | { status: 'pending' | 'running' | 'succeeded' | 'cancelled'; error: null }
  | { status: 'failed'; error: CatalogBatchError }
);

export interface CatalogBatchState {
  items: CatalogBatchItemState[];
  skipped: CatalogBatchSkippedItem[];
}

export type CatalogBatchResult =
  | { status: 'succeeded' }
  | { status: 'cancelled' }
  | { status: 'failed'; error: CatalogBatchError };

export interface CatalogBatchSummary {
  total: number;
  pending: number;
  running: number;
  succeeded: number;
  failed: number;
  cancelled: number;
  completed: number;
  skipped: number;
  done: boolean;
}

export function createCatalogBatchPlan(
  apps: readonly ManagedCatalogApp[],
  mode: BatchMode,
  includeUpgrades: boolean
): CatalogBatchPlan {
  const plan: CatalogBatchPlan = { items: [], skipped: [] };
  const candidates = mode === 'install'
    ? apps.filter((app) => app.installedVersion === null)
    : [];
  if (mode === 'upgrade' || includeUpgrades) {
    candidates.push(...apps.filter((app) => app.installedVersion !== null && app.updateAvailable));
  }

  for (const app of candidates) {
    const action = app.installedVersion === null ? 'install' : 'update';
    if (!app.remoteActionsAllowed || app.target === null) {
      plan.skipped.push({
        appId: app.appId,
        name: app.name,
        action,
        reason: '目录已过期或当前系统无可用制品'
      });
      continue;
    }
    plan.items.push({
      appId: app.appId,
      name: app.name,
      action,
      fromVersion: app.installedVersion,
      toVersion: app.latestVersion,
      permissions: [...(action === 'install' ? app.permissions : app.addedPermissions)]
    });
  }

  return plan;
}

export function createCatalogBatchState(plan: CatalogBatchPlan): CatalogBatchState {
  return {
    items: plan.items.map((item) => ({
      ...item,
      permissions: [...item.permissions],
      status: 'pending',
      error: null
    })),
    skipped: plan.skipped.map((item) => ({ ...item }))
  };
}

export function nextCatalogBatchItem(state: CatalogBatchState): CatalogBatchItemState | null {
  if (runningItemIndex(state) !== -1) return null;
  return state.items.find((item) => item.status === 'pending') ?? null;
}

export function startNextCatalogBatchItem(state: CatalogBatchState): CatalogBatchState {
  if (runningItemIndex(state) !== -1) throw new Error('A batch item is already running');
  const next = nextCatalogBatchItem(state);
  if (!next) return state;
  return {
    ...state,
    items: state.items.map((item) => item === next
      ? { ...item, status: 'running', error: null }
      : item)
  };
}

export function finishCatalogBatchItem(
  state: CatalogBatchState,
  result: CatalogBatchResult
): CatalogBatchState {
  const activeIndex = runningItemIndex(state);
  if (activeIndex === -1) throw new Error('Exactly one batch item must be running');
  return {
    ...state,
    items: state.items.map((item, index) => {
      if (index !== activeIndex) return item;
      if (result.status === 'succeeded') return { ...item, status: 'succeeded', error: null };
      if (result.status === 'cancelled') return { ...item, status: 'cancelled', error: null };
      return { ...item, status: 'failed', error: { ...result.error } };
    })
  };
}

export function cancelPendingCatalogBatchItems(state: CatalogBatchState): CatalogBatchState {
  runningItemIndex(state);
  return {
    ...state,
    items: state.items.map((item) => item.status === 'pending'
      ? { ...item, status: 'cancelled', error: null }
      : item)
  };
}

export function summarizeCatalogBatch(state: CatalogBatchState): CatalogBatchSummary {
  runningItemIndex(state);
  const counts = { pending: 0, running: 0, succeeded: 0, failed: 0, cancelled: 0 };
  for (const item of state.items) counts[item.status] += 1;
  return {
    total: state.items.length,
    ...counts,
    completed: counts.succeeded + counts.failed + counts.cancelled,
    skipped: state.skipped.length,
    done: counts.pending === 0 && counts.running === 0
  };
}

function runningItemIndex(state: CatalogBatchState) {
  const activeIndex = state.items.findIndex((item) => item.status === 'running');
  if (activeIndex !== -1 && state.items.some((item, index) =>
    index > activeIndex && item.status === 'running'
  )) {
    throw new Error('At most one batch item may be running');
  }
  return activeIndex;
}
