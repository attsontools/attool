import { nextTick, reactive, ref } from 'vue';
import { describe, expect, it, vi } from 'vitest';

import {
  createCatalogBatchController,
  type CatalogBatchControllerStore
} from './useCatalogBatchController';
import type { CatalogBatchPlan } from '../components/plugins/catalogBatch';
import type { PluginOperationSnapshot } from '../components/plugins/types';

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((resolvePromise, rejectPromise) => {
    resolve = resolvePromise;
    reject = rejectPromise;
  });
  return { promise, resolve, reject };
}

function operation(appId: string, stage: PluginOperationSnapshot['stage']): PluginOperationSnapshot {
  return {
    operationId: `operation-${appId}`,
    correlationId: `correlation-${appId}`,
    appId,
    name: appId,
    version: '2.0.0',
    publisherId: 'com.attson',
    publisherName: 'Attson',
    publisherKeyId: 'test-key',
    entry: 'ui/index.html',
    windows: {},
    permissions: [],
    nativeService: null,
    stage,
    steps: ['download', stage],
    downloadedBytes: stage === 'download' ? 64 : 128,
    totalBytes: 128,
    errorCode: null,
    message: null,
    finalAvailableVersion: null
  };
}

function plan(ids = ['A', 'B']): CatalogBatchPlan {
  return {
    items: ids.map((appId) => ({
      appId,
      name: appId,
      action: 'install' as const,
      fromVersion: null,
      toVersion: '2.0.0',
      permissions: []
    })),
    skipped: []
  };
}

function fakeStore(): CatalogBatchControllerStore & {
  operations: Map<string, PluginOperationSnapshot>;
} {
  const operations = reactive(new Map<string, PluginOperationSnapshot>());
  return {
    operations,
    error: ref(null),
    operationForApp: (appId) => operations.get(appId) ?? null,
    installCatalog: vi.fn(async (appId) => {
      const next = operation(appId, 'health-check');
      operations.set(appId, next);
      return next;
    }),
    updateCatalog: vi.fn(),
    completeCatalogInstall: vi.fn(async (operationId) => {
      const appId = operationId.replace('operation-', '');
      operations.set(appId, operation(appId, 'complete'));
      return {};
    }),
    failCatalogInstall: vi.fn(async (operationId) => {
      const appId = operationId.replace('operation-', '');
      const failed = operation(appId, 'error');
      failed.errorCode = 'PLUGIN_HEALTH_CHECK_FAILED';
      failed.message = '健康检查失败';
      operations.set(appId, failed);
      return failed;
    }),
    cancelCatalogInstall: vi.fn(async (operationId) => {
      const appId = operationId.replace('operation-', '');
      return operations.get(appId) ?? operation(appId, 'download');
    }),
    getOperation: vi.fn(async (operationId) => {
      const appId = operationId.replace('operation-', '');
      return operations.get(appId) ?? operation(appId, 'error');
    })
  };
}

describe('createCatalogBatchController', () => {
  it('keeps serial work running without a mounted view subscriber', async () => {
    const store = fakeStore();
    const controller = createCatalogBatchController(store);

    await controller.start(plan(), {});
    expect(controller.probeOperation.value?.appId).toBe('A');
    expect(store.installCatalog).toHaveBeenCalledTimes(1);

    await controller.handleProbeReady();
    expect(controller.probeOperation.value?.appId).toBe('B');
    expect(store.installCatalog).toHaveBeenCalledTimes(2);

    await controller.handleProbeReady();
    expect(controller.running.value).toBe(false);
    expect(controller.state.value?.items.map((item) => item.status))
      .toEqual(['succeeded', 'succeeded']);
  });

  it('keeps the batch mode available when the view subscriber remounts', async () => {
    const store = fakeStore();
    const controller = createCatalogBatchController(store);

    await controller.start(plan(['A']), {}, 'upgrade');

    expect(controller.mode.value).toBe('upgrade');
  });

  it('continues with the next item after an ordinary start failure', async () => {
    const store = fakeStore();
    vi.mocked(store.installCatalog)
      .mockRejectedValueOnce({ code: 'PLUGIN_DOWNLOAD_HTTP_FAILED', message: '下载失败' });
    store.error.value = { code: 'PLUGIN_DOWNLOAD_HTTP_FAILED', message: '下载失败' };
    const controller = createCatalogBatchController(store);

    await controller.start(plan(), {});

    expect(controller.state.value?.items.map((item) => item.status))
      .toEqual(['failed', 'running']);
    expect(controller.probeOperation.value?.appId).toBe('B');
  });

  it('cancels the active download and every queued item', async () => {
    const store = fakeStore();
    const active = deferred<PluginOperationSnapshot>();
    const downloading = operation('A', 'download');
    vi.mocked(store.installCatalog).mockImplementationOnce(async () => {
      store.operations.set('A', downloading);
      return active.promise;
    });
    const controller = createCatalogBatchController(store);
    const start = controller.start(plan(), {});
    await Promise.resolve();

    const cancelling = controller.cancel();
    expect(controller.state.value?.items.map((item) => item.status))
      .toEqual(['running', 'cancelled']);
    expect(store.cancelCatalogInstall).toHaveBeenCalledWith(downloading.operationId);

    store.error.value = { code: 'PLUGIN_OPERATION_CANCELLED', message: '已取消' };
    active.reject(store.error.value);
    await Promise.all([start, cancelling]);

    expect(controller.running.value).toBe(false);
    expect(controller.state.value?.items.map((item) => item.status))
      .toEqual(['cancelled', 'cancelled']);
  });

  it('retries cancellation after a phase-transition race rejects the first request', async () => {
    const store = fakeStore();
    const active = deferred<PluginOperationSnapshot>();
    const downloading = operation('A', 'download');
    vi.mocked(store.installCatalog).mockImplementationOnce(async () => {
      store.operations.set('A', downloading);
      return active.promise;
    });
    const cancelled = operation('A', 'error');
    cancelled.errorCode = 'PLUGIN_OPERATION_CANCELLED';
    cancelled.message = '已取消';
    vi.mocked(store.cancelCatalogInstall)
      .mockRejectedValueOnce({
        code: 'PLUGIN_OPERATION_NOT_CANCELLABLE',
        message: '操作正在切换阶段'
      })
      .mockImplementationOnce(async () => {
        store.operations.set('A', cancelled);
        return cancelled;
      });
    const controller = createCatalogBatchController(store);
    const start = controller.start(plan(), {});
    await nextTick();

    await controller.cancel();
    store.operations.set('A', operation('A', 'health-check'));
    await nextTick();

    expect(store.cancelCatalogInstall).toHaveBeenCalledTimes(2);
    expect(controller.running.value).toBe(false);
    expect(controller.state.value?.items.map((item) => item.status))
      .toEqual(['cancelled', 'cancelled']);

    active.reject({ code: 'PLUGIN_OPERATION_CANCELLED', message: '已取消' });
    await start;
  });

  it('waits for activation to finish safely after batch cancellation', async () => {
    const store = fakeStore();
    const activation = deferred<unknown>();
    vi.mocked(store.completeCatalogInstall).mockImplementation(async (operationId) => {
      const appId = operationId.replace('operation-', '');
      store.operations.set(appId, operation(appId, 'activate'));
      await activation.promise;
      store.operations.set(appId, operation(appId, 'complete'));
      return {};
    });
    vi.mocked(store.cancelCatalogInstall).mockRejectedValue({
      code: 'PLUGIN_OPERATION_NOT_CANCELLABLE', message: '正在安全完成'
    });
    const controller = createCatalogBatchController(store);
    await controller.start(plan(), {});
    expect(controller.probeOperation.value?.appId).toBe('A');

    const settling = controller.handleProbeReady();
    expect(controller.settling.value).toBe(true);
    const cancelling = controller.cancel();
    expect(controller.cancelling.value).toBe(true);
    expect(controller.running.value).toBe(true);

    activation.resolve({});
    await Promise.all([settling, cancelling]);

    expect(controller.state.value?.items.map((item) => item.status))
      .toEqual(['succeeded', 'cancelled']);
    expect(controller.running.value).toBe(false);
  });
});
