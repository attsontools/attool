import { describe, expect, it } from 'vitest';

import { createCatalogBatchState, nextCatalogBatchItem, startNextCatalogBatchItem, summarizeCatalogBatch } from './catalogBatch';
import { retryCatalogBatchCleanup, settleCatalogBatchOperation } from './catalogBatchSettlement';
import type { CatalogBatchError } from './catalogBatch';
import type { PluginOperationSnapshot } from './types';

function runningBatch() {
  return startNextCatalogBatchItem(createCatalogBatchState({
    items: ['A', 'B'].map((appId) => ({
      appId, name: appId, action: 'install' as const, fromVersion: null,
      toVersion: '2.0.0', permissions: []
    })),
    skipped: []
  }));
}

const activationFailure = { code: 'PLUGIN_REPLACEMENT_FAILED', message: 'service replacement failed' };
const cleanupFailure = { code: 'PLUGIN_STORE_LOCK_FAILED', message: 'cleanup lock failed' };
const healthFailure = { code: 'PLUGIN_HEALTH_CHECK_FAILED', message: 'handshake failed' };
const notPending = { code: 'PLUGIN_OPERATION_NOT_PENDING', message: 'operation is not pending' };
const activationCleanupFailure = { code: 'PLUGIN_ACTIVATION_CLEANUP_FAILED', message: 'activation cleanup requires recovery' };
const error = (reason: unknown) => reason as CatalogBatchError;

function operation(overrides: Partial<PluginOperationSnapshot> = {}): PluginOperationSnapshot {
  return {
    operationId: 'operation-A', correlationId: 'correlation-A', appId: 'A', name: 'A',
    version: '2.0.0', publisherId: 'com.attson', publisherName: 'Attson',
    publisherKeyId: 'test-key', entry: 'ui/index.html', windows: {}, permissions: [],
    nativeService: null, stage: 'health-check', steps: ['download', 'verify', 'staging', 'health-check'],
    downloadedBytes: 4096, totalBytes: 4096, errorCode: null, message: null,
    finalAvailableVersion: null, ...overrides
  };
}

describe('Catalog batch settlement', () => {
  it('continues after activation already consumed pending work and confirmed the exact operation terminal, then finishes the batch', async () => {
    let pending = true;
    let backendOperation = operation();
    const calls: string[] = [];
    const settled = await settleCatalogBatchOperation(runningBatch(), 'operation-A', true, {
      complete: async () => {
        calls.push('complete');
        pending = false;
        backendOperation = operation({ stage: 'error', errorCode: activationFailure.code, message: activationFailure.message });
        throw activationFailure;
      },
      cleanup: async () => {
        calls.push('cleanup');
        if (!pending) throw notPending;
        throw new Error('Activation should have consumed pending work');
      },
      getOperation: async (operationId: string) => {
        calls.push(`query:${operationId}`);
        return backendOperation;
      },
      error
    });

    expect(settled.cleanup).toBeNull();
    expect(settled.state.items[0]).toMatchObject({ status: 'failed', error: activationFailure });
    expect(nextCatalogBatchItem(settled.state)?.appId).toBe('B');
    expect(calls).toEqual(['complete', 'cleanup', 'query:operation-A']);

    const finished = await settleCatalogBatchOperation(startNextCatalogBatchItem(settled.state), 'operation-B', true, {
      complete: async () => {},
      cleanup: async () => { throw new Error('Successful activation must not be cleaned up'); },
      getOperation: async () => { throw new Error('Successful activation does not need reconciliation'); },
      error
    });
    expect(finished.cleanup).toBeNull();
    expect(summarizeCatalogBatch(finished.state)).toMatchObject({ succeeded: 1, failed: 1, running: 0, done: true });
  });

  it.each([
    { name: 'nonterminal operation', snapshot: operation({ stage: 'activate' }), failure: activationFailure },
    { name: 'different operation', snapshot: operation({ operationId: 'older-operation', stage: 'error' }), failure: activationFailure },
    { name: 'different app', snapshot: operation({ appId: 'B', stage: 'error' }), failure: activationFailure },
    { name: 'terminal cleanup failure', snapshot: operation({ stage: 'error', errorCode: activationCleanupFailure.code }), failure: activationFailure },
    { name: 'original cleanup failure', snapshot: operation({ stage: 'error' }), failure: activationCleanupFailure }
  ])('retains ownership after not-pending when reconciliation finds $name', async ({ snapshot, failure }) => {
    const initial = runningBatch();
    const options = {
      complete: async () => { throw failure; },
      cleanup: async () => { throw notPending; },
      getOperation: async () => snapshot,
      error
    };
    const blocked = await settleCatalogBatchOperation(initial, 'operation-A', true, options);
    const retried = await retryCatalogBatchCleanup(blocked.state, blocked.cleanup!, options);

    expect(retried.state).toBe(initial);
    expect(retried.cleanup).toEqual({ operationId: 'operation-A', failure, error: notPending });
    expect(nextCatalogBatchItem(retried.state)).toBeNull();
    expect(summarizeCatalogBatch(retried.state)).toMatchObject({ running: 1, done: false });
  });

  it('holds the lock when confirmation fails and releases only after a retry confirms the exact terminal failure', async () => {
    const initial = runningBatch();
    const options = {
      complete: async () => { throw activationFailure; },
      cleanup: async () => { throw notPending; },
      getOperation: async () => { throw new Error('operation query unavailable'); },
      error
    };
    const blocked = await settleCatalogBatchOperation(initial, 'operation-A', true, options);
    expect(blocked.state).toBe(initial);
    expect(blocked.cleanup).toEqual({ operationId: 'operation-A', failure: activationFailure, error: notPending });
    expect(nextCatalogBatchItem(blocked.state)).toBeNull();

    const released = await retryCatalogBatchCleanup(blocked.state, blocked.cleanup!, {
      ...options,
      getOperation: async () => operation({ stage: 'error', errorCode: activationFailure.code, message: activationFailure.message })
    });
    expect(released.cleanup).toBeNull();
    expect(released.state.items[0]).toMatchObject({ status: 'failed', error: activationFailure });
    expect(nextCatalogBatchItem(released.state)?.appId).toBe('B');
  });

  it('keeps the current item active after completion and cleanup reject, then advances only after cleanup retry resolves', async () => {
    let backendActive = true;
    const calls: string[] = [];
    const initial = runningBatch();
    const options = {
      complete: async () => { calls.push('complete'); throw activationFailure; },
      cleanup: async () => { calls.push('cleanup'); throw cleanupFailure; },
      getOperation: async () => operation({ stage: 'activate' }),
      error
    };

    const blocked = await settleCatalogBatchOperation(initial, 'operation-A', true, options);

    expect(calls).toEqual(['complete', 'cleanup']);
    expect(backendActive).toBe(true);
    expect(blocked.state).toBe(initial);
    expect(blocked.state.items.map((item) => item.status)).toEqual(['running', 'pending']);
    expect(nextCatalogBatchItem(blocked.state)).toBeNull();
    expect(summarizeCatalogBatch(blocked.state)).toMatchObject({ running: 1, completed: 0, done: false });
    expect(blocked.cleanup).toEqual({ operationId: 'operation-A', failure: activationFailure, error: cleanupFailure });

    let resolveCleanup!: () => void;
    const retried = retryCatalogBatchCleanup(blocked.state, blocked.cleanup!, {
      ...options,
      cleanup: async () => {
        calls.push('retry-start');
        await new Promise<void>((resolve) => { resolveCleanup = resolve; });
        backendActive = false;
        calls.push('retry-end');
        return healthFailure;
      }
    });
    expect(nextCatalogBatchItem(blocked.state)).toBeNull();
    expect(backendActive).toBe(true);
    resolveCleanup();
    const released = await retried;

    expect(backendActive).toBe(false);
    expect(calls).toEqual(['complete', 'cleanup', 'retry-start', 'retry-end']);
    expect(released.cleanup).toBeNull();
    expect(released.state.items[0]).toMatchObject({ status: 'failed', error: activationFailure });
    expect(nextCatalogBatchItem(released.state)?.appId).toBe('B');
  });

  it('keeps a failed probe active across repeated cleanup errors and preserves the stable error until retry succeeds', async () => {
    const initial = runningBatch();
    const options = {
      complete: async () => { throw new Error('A failed probe must not activate'); },
      cleanup: async () => { throw cleanupFailure; },
      getOperation: async () => operation(),
      error
    };
    const blocked = await settleCatalogBatchOperation(initial, 'operation-A', false, options);
    const blockedAgain = await retryCatalogBatchCleanup(blocked.state, blocked.cleanup!, options);

    expect(blockedAgain.state.items.map((item) => item.status)).toEqual(['running', 'pending']);
    expect(blockedAgain.cleanup).toEqual({ operationId: 'operation-A', failure: null, error: cleanupFailure });
    expect(nextCatalogBatchItem(blockedAgain.state)).toBeNull();

    const released = await retryCatalogBatchCleanup(blockedAgain.state, blockedAgain.cleanup!, {
      ...options, cleanup: async () => healthFailure
    });
    expect(released.cleanup).toBeNull();
    expect(released.state.items[0]).toMatchObject({ status: 'failed', error: healthFailure });
    expect(nextCatalogBatchItem(released.state)?.appId).toBe('B');
  });

  it('cleans up a rejected completion before recording its original failure', async () => {
    let backendActive = true;
    const settled = await settleCatalogBatchOperation(runningBatch(), 'operation-A', true, {
      complete: async () => { throw activationFailure; },
      cleanup: async () => { backendActive = false; return healthFailure; },
      getOperation: async () => operation(),
      error
    });

    expect(backendActive).toBe(false);
    expect(settled.cleanup).toBeNull();
    expect(settled.state.items[0]).toMatchObject({ status: 'failed', error: activationFailure });
    expect(nextCatalogBatchItem(settled.state)?.appId).toBe('B');
  });

  it('records successful activation without requesting cleanup', async () => {
    const settled = await settleCatalogBatchOperation(runningBatch(), 'operation-A', true, {
      complete: async () => {},
      cleanup: async () => { throw new Error('A successful activation must not be cleaned up'); },
      getOperation: async () => operation(),
      error
    });

    expect(settled.cleanup).toBeNull();
    expect(settled.state.items[0]).toMatchObject({ status: 'succeeded', error: null });
    expect(nextCatalogBatchItem(settled.state)?.appId).toBe('B');
  });
});
