import { finishCatalogBatchItem } from './catalogBatch';
import type { CatalogBatchError, CatalogBatchState } from './catalogBatch';
import type { PluginOperationSnapshot } from './types';

export interface CatalogBatchCleanup {
  operationId: string;
  failure: CatalogBatchError | null;
  error: CatalogBatchError;
}

interface SettlementOptions {
  complete(operationId: string): Promise<unknown>;
  cleanup(operationId: string): Promise<CatalogBatchError>;
  getOperation(operationId: string): Promise<PluginOperationSnapshot>;
  error(reason: unknown): CatalogBatchError;
}

interface SettlementResult {
  state: CatalogBatchState;
  cleanup: CatalogBatchCleanup | null;
}

export async function settleCatalogBatchOperation(
  state: CatalogBatchState,
  operationId: string,
  ready: boolean,
  options: SettlementOptions
): Promise<SettlementResult> {
  let failure: CatalogBatchError | null = null;
  if (ready) {
    try {
      await options.complete(operationId);
      return { state: finishCatalogBatchItem(state, { status: 'succeeded' }), cleanup: null };
    } catch (reason) {
      failure = options.error(reason);
    }
  }
  return cleanUp(state, operationId, failure, options);
}

export function retryCatalogBatchCleanup(
  state: CatalogBatchState,
  cleanup: CatalogBatchCleanup,
  options: SettlementOptions
): Promise<SettlementResult> {
  return cleanUp(state, cleanup.operationId, cleanup.failure, options);
}

async function cleanUp(
  state: CatalogBatchState,
  operationId: string,
  failure: CatalogBatchError | null,
  options: SettlementOptions
): Promise<SettlementResult> {
  try {
    const cleanupFailure = await options.cleanup(operationId);
    return {
      state: finishCatalogBatchItem(state, { status: 'failed', error: failure ?? cleanupFailure }),
      cleanup: null
    };
  } catch (reason) {
    const error = options.error(reason);
    try {
      const operation = await options.getOperation(operationId);
      const active = state.items.find((item) => item.status === 'running');
      if (operation.operationId === operationId && operation.appId === active?.appId &&
        ['error', 'rolled-back', 'complete'].includes(operation.stage) &&
        operation.errorCode !== 'PLUGIN_ACTIVATION_CLEANUP_FAILED' &&
        failure?.code !== 'PLUGIN_ACTIVATION_CLEANUP_FAILED') {
        return {
          state: finishCatalogBatchItem(state, {
            status: 'failed',
            error: failure ?? { code: operation.errorCode ?? error.code, message: operation.message ?? error.message }
          }),
          cleanup: null
        };
      }
    } catch {
      // An unconfirmed operation must retain ownership until cleanup or reconciliation succeeds.
    }
    return { state, cleanup: { operationId, failure, error } };
  }
}
