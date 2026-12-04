import { computed, ref, watch, type Ref } from 'vue';

import {
  cancelPendingCatalogBatchItems,
  createCatalogBatchState,
  finishCatalogBatchItem,
  nextCatalogBatchItem,
  startNextCatalogBatchItem,
  summarizeCatalogBatch,
  type BatchMode,
  type CatalogBatchError,
  type CatalogBatchPlan,
  type CatalogBatchState
} from '../components/plugins/catalogBatch';
import {
  retryCatalogBatchCleanup,
  settleCatalogBatchOperation,
  type CatalogBatchCleanup
} from '../components/plugins/catalogBatchSettlement';
import type { PluginOperationSnapshot } from '../components/plugins/types';

type StableError = { code: string; message: string };

export interface CatalogBatchControllerStore {
  error: Ref<StableError | null>;
  operationForApp(appId: string): PluginOperationSnapshot | null;
  installCatalog(appId: string, acceptedPermissions: string[]): Promise<PluginOperationSnapshot>;
  updateCatalog(appId: string, acceptedPermissions: string[]): Promise<PluginOperationSnapshot>;
  completeCatalogInstall(operationId: string): Promise<unknown>;
  failCatalogInstall(operationId: string): Promise<PluginOperationSnapshot>;
  cancelCatalogInstall(operationId: string): Promise<PluginOperationSnapshot>;
  getOperation(operationId: string): Promise<PluginOperationSnapshot>;
}

export function createCatalogBatchController(store: CatalogBatchControllerStore) {
  const state = ref<CatalogBatchState | null>(null);
  const running = ref(false);
  const mode = ref<BatchMode>('install');
  const cancelling = ref(false);
  const operationId = ref<string | null>(null);
  const previousOperationId = ref<string | null>(null);
  const settling = ref(false);
  const cleanup = ref<CatalogBatchCleanup | null>(null);
  let acceptedPermissions: Record<string, string[]> = {};
  const requestedCancellations = new Set<string>();
  const cancellationRequestsInFlight = new Set<string>();

  const summary = computed(() => state.value ? summarizeCatalogBatch(state.value) : null);
  const activeItem = computed(() =>
    state.value?.items.find((item) => item.status === 'running') ?? null
  );
  const operation = computed(() => currentOperation());
  const probeOperation = computed(() => {
    const current = operation.value;
    return operationId.value && current?.stage === 'health-check' && current.entry &&
      !settling.value && !cleanup.value && !cancelling.value
      ? current
      : null;
  });

  function currentOperation() {
    const item = activeItem.value;
    if (!item) return null;
    const current = store.operationForApp(item.appId);
    if (!current) return null;
    return operationId.value
      ? current.operationId === operationId.value ? current : null
      : current.operationId !== previousOperationId.value ? current : null;
  }

  function failure(reason?: unknown, current?: PluginOperationSnapshot | null): CatalogBatchError {
    if (current?.errorCode) {
      return { code: current.errorCode, message: current.message ?? '应用操作失败' };
    }
    if (reason && typeof reason === 'object') {
      const candidate = reason as Partial<StableError>;
      if (candidate.code && candidate.message) {
        return { code: candidate.code, message: candidate.message };
      }
    }
    if (store.error.value) return { ...store.error.value };
    return { code: 'PLUGIN_INSTALL_FAILED', message: String(reason ?? '应用操作失败') };
  }

  function finishCurrent(current: PluginOperationSnapshot) {
    if (!state.value || !activeItem.value) return;
    state.value = finishCatalogBatchItem(state.value,
      current.stage === 'complete'
        ? { status: 'succeeded' }
        : current.errorCode === 'PLUGIN_OPERATION_CANCELLED'
          ? { status: 'cancelled' }
          : { status: 'failed', error: failure(undefined, current) }
    );
    operationId.value = null;
  }

  function finishIfDone() {
    if (!state.value || !summarizeCatalogBatch(state.value).done) return false;
    running.value = false;
    cancelling.value = false;
    requestedCancellations.clear();
    cancellationRequestsInFlight.clear();
    return true;
  }

  async function start(
    plan: CatalogBatchPlan,
    permissions: Record<string, string[]>,
    batchMode: BatchMode = 'install'
  ) {
    if (running.value || !plan.items.length) return;
    mode.value = batchMode;
    acceptedPermissions = Object.fromEntries(
      Object.entries(permissions).map(([appId, values]) => [appId, [...values]])
    );
    state.value = createCatalogBatchState(plan);
    running.value = true;
    cancelling.value = false;
    cleanup.value = null;
    operationId.value = null;
    previousOperationId.value = null;
    requestedCancellations.clear();
    cancellationRequestsInFlight.clear();
    await startNextItem();
  }

  async function startNextItem() {
    while (running.value && state.value) {
      const next = nextCatalogBatchItem(state.value);
      if (!next) {
        finishIfDone();
        return;
      }
      state.value = startNextCatalogBatchItem(state.value);
      previousOperationId.value = store.operationForApp(next.appId)?.operationId ?? null;
      operationId.value = null;
      try {
        const current = next.action === 'update'
          ? await store.updateCatalog(next.appId, [...(acceptedPermissions[next.appId] ?? [])])
          : await store.installCatalog(next.appId, [...(acceptedPermissions[next.appId] ?? [])]);
        operationId.value = current.operationId;
        if (!['complete', 'error', 'rolled-back'].includes(current.stage)) return;
        finishCurrent(current);
      } catch (reason) {
        if (!state.value || !activeItem.value) return;
        const error = failure(reason, currentOperation());
        state.value = finishCatalogBatchItem(state.value,
          error.code === 'PLUGIN_OPERATION_CANCELLED'
            ? { status: 'cancelled' }
            : { status: 'failed', error }
        );
        operationId.value = null;
      }
    }
  }

  const settlementOptions = {
    complete: (id: string) => store.completeCatalogInstall(id),
    getOperation: (id: string) => store.getOperation(id),
    cleanup: async (id: string): Promise<CatalogBatchError> => {
      const failed = await store.failCatalogInstall(id);
      if (!['error', 'rolled-back', 'complete'].includes(failed.stage)) {
        throw { code: 'PLUGIN_CLEANUP_INCOMPLETE', message: '操作仍在执行，请重试清理' };
      }
      return {
        code: failed.errorCode ?? 'PLUGIN_HEALTH_CHECK_FAILED',
        message: failed.message ?? '应用健康检查失败'
      };
    },
    error: (reason: unknown) => failure(reason)
  };

  async function settleProbe(ready: boolean) {
    const current = probeOperation.value;
    if (!running.value || !state.value || !current || settling.value || cleanup.value) return;
    settling.value = true;
    try {
      const result = await settleCatalogBatchOperation(
        state.value, current.operationId, ready, settlementOptions
      );
      state.value = cancelling.value
        ? cancelPendingCatalogBatchItems(result.state)
        : result.state;
      cleanup.value = result.cleanup;
      if (!result.cleanup) operationId.value = null;
    } finally {
      settling.value = false;
    }
    if (!cleanup.value) await startNextItem();
  }

  async function retryCleanup() {
    if (!running.value || !state.value || !cleanup.value || settling.value) return;
    settling.value = true;
    try {
      const result = await retryCatalogBatchCleanup(state.value, cleanup.value, settlementOptions);
      state.value = cancelling.value
        ? cancelPendingCatalogBatchItems(result.state)
        : result.state;
      cleanup.value = result.cleanup;
      if (!result.cleanup) operationId.value = null;
    } finally {
      settling.value = false;
    }
    if (!cleanup.value) await startNextItem();
  }

  async function requestCurrentCancellation(current: PluginOperationSnapshot | null) {
    if (!current || requestedCancellations.has(current.operationId) ||
        cancellationRequestsInFlight.has(current.operationId) ||
        !['download', 'verify', 'staging', 'health-check'].includes(current.stage)) return;
    cancellationRequestsInFlight.add(current.operationId);
    let delivered = false;
    try {
      const cancelled = await store.cancelCatalogInstall(current.operationId);
      requestedCancellations.add(current.operationId);
      delivered = true;
      if (['complete', 'error', 'rolled-back'].includes(cancelled.stage) && activeItem.value) {
        finishCurrent(cancelled);
        finishIfDone();
      }
    } catch {
      // Activate and rollback are allowed to reach a safe terminal state.
    } finally {
      cancellationRequestsInFlight.delete(current.operationId);
    }
    const latest = currentOperation();
    if (!delivered && cancelling.value && latest?.operationId === current.operationId &&
        latest.stage !== current.stage) {
      await requestCurrentCancellation(latest);
    }
  }

  async function cancel() {
    if (!running.value || !state.value || cancelling.value) return;
    cancelling.value = true;
    state.value = cancelPendingCatalogBatchItems(state.value);
    await requestCurrentCancellation(currentOperation());
    finishIfDone();
  }

  function clear() {
    if (running.value) return;
    state.value = null;
    cleanup.value = null;
    operationId.value = null;
    previousOperationId.value = null;
    acceptedPermissions = {};
    requestedCancellations.clear();
    cancellationRequestsInFlight.clear();
  }

  watch(operation, (current) => {
    if (cancelling.value) void requestCurrentCancellation(current);
  });

  return {
    state,
    mode,
    running,
    cancelling,
    settling,
    cleanup,
    summary,
    activeItem,
    operation,
    probeOperation,
    start,
    cancel,
    clear,
    retryCleanup,
    handleProbeReady: () => settleProbe(true),
    handleProbeFailed: () => settleProbe(false)
  };
}

export type CatalogBatchController = ReturnType<typeof createCatalogBatchController>;
