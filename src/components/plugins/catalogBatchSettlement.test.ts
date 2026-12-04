import { describe, expect, it } from 'vitest';

import { createCatalogBatchState, nextCatalogBatchItem, startNextCatalogBatchItem, summarizeCatalogBatch } from './catalogBatch';
import { retryCatalogBatchCleanup, settleCatalogBatchOperation } from './catalogBatchSettlement';
import type { CatalogBatchError } from './catalogBatch';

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
const error = (reason: unknown) => reason as CatalogBatchError;

describe('Catalog batch settlement', () => {
  it('keeps the current item active after completion and cleanup reject, then advances only after cleanup retry resolves', async () => {
    let backendActive = true;
    const calls: string[] = [];
    const initial = runningBatch();
    const options = {
      complete: async () => { calls.push('complete'); throw activationFailure; },
      cleanup: async () => { calls.push('cleanup'); throw cleanupFailure; },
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
      error
    });

    expect(settled.cleanup).toBeNull();
    expect(settled.state.items[0]).toMatchObject({ status: 'succeeded', error: null });
    expect(nextCatalogBatchItem(settled.state)?.appId).toBe('B');
  });
});
