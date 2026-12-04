import { describe, expect, it } from 'vitest';

import {
  createCatalogBatchPlan,
  createCatalogBatchState,
  cancelPendingCatalogBatchItems,
  finishCatalogBatchItem,
  nextCatalogBatchItem,
  startNextCatalogBatchItem,
  summarizeCatalogBatch
} from './catalogBatch';
import type { CatalogBatchState } from './catalogBatch';
import type { ManagedCatalogApp } from './types';

function catalogApp(appId: string, overrides: Partial<ManagedCatalogApp> = {}): ManagedCatalogApp {
  return {
    appId,
    name: appId,
    description: 'Catalog application',
    publisherId: 'com.attson',
    publisherName: 'Attson',
    icon: 'tool',
    latestVersion: '2.0.0',
    publishedAt: '2026-12-04T00:00:00Z',
    notes: '',
    publisherKeyId: 'publisher-2026-01',
    hostApiMin: '2.0.0',
    hostApiMax: '2.x',
    permissions: ['host.theme.read', 'host.file.save'],
    target: {
      os: 'macos',
      arch: 'aarch64',
      url: 'https://github.com/attsontools/app/releases/download/v2.0.0/app.atpkg',
      fileName: 'app.atpkg',
      size: 4096,
      sha256: 'a'.repeat(64)
    },
    installedVersion: null,
    enabled: null,
    installedAt: null,
    remoteActionsAllowed: true,
    updateAvailable: false,
    addedPermissions: ['host.file.save'],
    removedPermissions: [],
    ...overrides
  };
}

const apps = [
  catalogApp('com.attson.codec'),
  catalogApp('com.attson.image', {
    installedVersion: '1.0.0', enabled: true, updateAvailable: true
  }),
  catalogApp('com.attson.current', {
    installedVersion: '2.0.0', enabled: true, remoteActionsAllowed: false
  }),
  catalogApp('com.attson.expired', { remoteActionsAllowed: false }),
  catalogApp('com.attson.text'),
  catalogApp('com.attson.missing-target', { target: null }),
  catalogApp('com.attson.remote-disabled', {
    installedVersion: '1.0.0', enabled: false, updateAvailable: true,
    remoteActionsAllowed: false
  })
];

describe('createCatalogBatchPlan', () => {
  it('selects uninstalled actionable apps in Catalog order', () => {
    expect(createCatalogBatchPlan(apps, 'install', false).items.map((item) => item.appId))
      .toEqual(['com.attson.codec', 'com.attson.text']);
  });

  it('appends upgrades after uninstalled apps while keeping Catalog order within each group', () => {
    const plan = createCatalogBatchPlan([
      ...apps,
      catalogApp('com.attson.download', { installedVersion: '1.0.0', updateAvailable: true })
    ], 'install', true);

    expect(plan.items.map((item) => [item.appId, item.action])).toEqual([
      ['com.attson.codec', 'install'],
      ['com.attson.text', 'install'],
      ['com.attson.image', 'update'],
      ['com.attson.download', 'update']
    ]);
  });

  it('selects only actionable installed upgrades regardless of the includeUpgrades option', () => {
    for (const includeUpgrades of [false, true]) {
      expect(createCatalogBatchPlan(apps, 'upgrade', includeUpgrades).items)
        .toEqual([expect.objectContaining({ appId: 'com.attson.image', action: 'update' })]);
    }
  });

  it('snapshots all install permissions and only added upgrade permissions', () => {
    expect(createCatalogBatchPlan(apps, 'install', true).items).toEqual([
      {
        appId: 'com.attson.codec', name: 'com.attson.codec', action: 'install',
        fromVersion: null, toVersion: '2.0.0',
        permissions: ['host.theme.read', 'host.file.save']
      },
      {
        appId: 'com.attson.text', name: 'com.attson.text', action: 'install',
        fromVersion: null, toVersion: '2.0.0',
        permissions: ['host.theme.read', 'host.file.save']
      },
      {
        appId: 'com.attson.image', name: 'com.attson.image', action: 'update',
        fromVersion: '1.0.0', toVersion: '2.0.0', permissions: ['host.file.save']
      }
    ]);
  });

  it('records unavailable candidates with a stable reason and omits installed current apps', () => {
    expect(createCatalogBatchPlan(apps, 'install', true).skipped).toEqual([
      {
        appId: 'com.attson.expired', name: 'com.attson.expired', action: 'install',
        reason: '目录已过期或当前系统无可用制品'
      },
      {
        appId: 'com.attson.missing-target', name: 'com.attson.missing-target', action: 'install',
        reason: '目录已过期或当前系统无可用制品'
      },
      {
        appId: 'com.attson.remote-disabled', name: 'com.attson.remote-disabled', action: 'update',
        reason: '目录已过期或当前系统无可用制品'
      }
    ]);
    expect(createCatalogBatchPlan(apps, 'install', false).skipped.map((item) => item.appId))
      .toEqual(['com.attson.expired', 'com.attson.missing-target']);
    expect(createCatalogBatchPlan(apps, 'upgrade', false).skipped.map((item) => item.appId))
      .toEqual(['com.attson.remote-disabled']);
  });

  it('allows an upgrade with no newly requested permissions', () => {
    expect(createCatalogBatchPlan([
      catalogApp('com.attson.image', {
        installedVersion: '1.0.0', updateAvailable: true, addedPermissions: []
      })
    ], 'upgrade', false).items[0].permissions).toEqual([]);
  });

  it('leaves frozen inputs untouched and detaches permission arrays from the Catalog', () => {
    const source = [
      catalogApp('com.attson.codec'),
      catalogApp('com.attson.image', { installedVersion: '1.0.0', updateAvailable: true })
    ];
    const before = JSON.stringify(source);
    for (const app of source) {
      Object.freeze(app.permissions);
      Object.freeze(app.addedPermissions);
      Object.freeze(app);
    }
    Object.freeze(source);

    const plan = createCatalogBatchPlan(source, 'install', true);
    plan.items[0].permissions.push('host.notification.show');
    plan.items[1].permissions.push('host.notification.show');

    expect(JSON.stringify(source)).toBe(before);
  });

  it('returns an empty plan when there are no candidates', () => {
    expect(createCatalogBatchPlan([], 'install', true)).toEqual({ items: [], skipped: [] });
    expect(createCatalogBatchPlan([apps[2]], 'upgrade', false))
      .toEqual({ items: [], skipped: [] });
  });
});

describe('CatalogBatchState', () => {
  function initialState() {
    return createCatalogBatchState(createCatalogBatchPlan(apps, 'install', true));
  }

  it('exposes the next pending item only after success or failure releases the active item', () => {
    let state = createCatalogBatchState(createCatalogBatchPlan([
      catalogApp('A'), catalogApp('B'), catalogApp('C')
    ], 'install', false));
    const order: string[] = [];
    for (const appId of ['A', 'B', 'C']) {
      expect(nextCatalogBatchItem(state)?.appId).toBe(appId);
      expect(state.items.filter((item) => item.status === 'running')).toHaveLength(0);
      state = startNextCatalogBatchItem(state);
      order.push(state.items.find((item) => item.status === 'running')!.appId);
      expect(state.items.filter((item) => item.status === 'running')).toHaveLength(1);
      expect(nextCatalogBatchItem(state)).toBeNull();
      state = finishCatalogBatchItem(state, appId === 'B'
        ? { status: 'failed', error: { code: 'PLUGIN_DOWNLOAD_HTTP_FAILED', message: 'download failed' } }
        : { status: 'succeeded' });
      expect(state.items.filter((item) => item.status === 'running')).toHaveLength(0);
    }
    expect(order).toEqual(['A', 'B', 'C']);
    expect(state.items[1].error)
      .toEqual({ code: 'PLUGIN_DOWNLOAD_HTTP_FAILED', message: 'download failed' });
    expect(nextCatalogBatchItem(state)).toBeNull();
    expect(summarizeCatalogBatch(state)).toMatchObject({ succeeded: 2, failed: 1, done: true });
  });

  it('runs in plan order and continues after a failure to summarize two successes and one failure', () => {
    const initial = initialState();
    expect(initial.items.map((item) => item.status)).toEqual(['pending', 'pending', 'pending']);
    expect(summarizeCatalogBatch(initial)).toEqual({
      total: 3, pending: 3, running: 0, succeeded: 0, failed: 0, cancelled: 0, completed: 0,
      skipped: 3, done: false
    });

    const firstRunning = startNextCatalogBatchItem(initial);
    expect(firstRunning.items.map((item) => item.status)).toEqual(['running', 'pending', 'pending']);
    expect(summarizeCatalogBatch(firstRunning).done).toBe(false);
    const firstFinished = finishCatalogBatchItem(firstRunning, { status: 'succeeded' });
    const secondRunning = startNextCatalogBatchItem(firstFinished);
    expect(secondRunning.items.map((item) => item.status)).toEqual(['succeeded', 'running', 'pending']);
    const secondFinished = finishCatalogBatchItem(secondRunning, {
      status: 'failed', error: { code: 'PACKAGE_DOWNLOAD_FAILED', message: '网络连接中断' }
    });
    const thirdRunning = startNextCatalogBatchItem(secondFinished);
    expect(thirdRunning.items.map((item) => item.status)).toEqual(['succeeded', 'failed', 'running']);
    expect(summarizeCatalogBatch(thirdRunning)).toEqual({
      total: 3, pending: 0, running: 1, succeeded: 1, failed: 1, cancelled: 0, completed: 2,
      skipped: 3, done: false
    });
    const finished = finishCatalogBatchItem(thirdRunning, { status: 'succeeded' });

    expect(finished.items.map((item) => item.appId))
      .toEqual(['com.attson.codec', 'com.attson.text', 'com.attson.image']);
    expect(finished.items.map((item) => [item.status, item.error])).toEqual([
      ['succeeded', null],
      ['failed', { code: 'PACKAGE_DOWNLOAD_FAILED', message: '网络连接中断' }],
      ['succeeded', null]
    ]);
    expect(summarizeCatalogBatch(finished)).toEqual({
      total: 3, pending: 0, running: 0, succeeded: 2, failed: 1, cancelled: 0, completed: 3,
      skipped: 3, done: true
    });
    expect(startNextCatalogBatchItem(finished)).toBe(finished);
    expect(initial.items.map((item) => item.status)).toEqual(['pending', 'pending', 'pending']);
    expect(firstRunning.items.map((item) => item.status)).toEqual(['running', 'pending', 'pending']);
    expect(secondRunning.items.map((item) => item.status)).toEqual(['succeeded', 'running', 'pending']);
  });

  it('rejects starting a second item while an item is active', () => {
    const running = startNextCatalogBatchItem(initialState());

    expect(() => startNextCatalogBatchItem(running)).toThrow('A batch item is already running');
    expect(running.items.map((item) => item.status)).toEqual(['running', 'pending', 'pending']);
  });

  it('rejects completing with no active item, including duplicate completion', () => {
    const initial = initialState();
    const finished = finishCatalogBatchItem(startNextCatalogBatchItem(initial), { status: 'succeeded' });

    expect(() => finishCatalogBatchItem(initial, { status: 'succeeded' }))
      .toThrow('Exactly one batch item must be running');
    expect(() => finishCatalogBatchItem(finished, {
      status: 'failed', error: { code: 'LATE_ERROR', message: 'Late completion' }
    })).toThrow('Exactly one batch item must be running');
  });

  it('rejects states with multiple active items in both transitions and summaries', () => {
    const initial = initialState();
    const invalid: CatalogBatchState = {
      ...initial,
      items: initial.items.map((item, index) => index < 2
        ? { ...item, status: 'running', error: null }
        : item)
    };

    expect(() => startNextCatalogBatchItem(invalid)).toThrow('At most one batch item may be running');
    expect(() => finishCatalogBatchItem(invalid, { status: 'succeeded' }))
      .toThrow('At most one batch item may be running');
    expect(() => summarizeCatalogBatch(invalid)).toThrow('At most one batch item may be running');
  });

  it('snapshots plan contents and errors without mutating frozen states', () => {
    const plan = createCatalogBatchPlan(apps, 'install', true);
    const initial = createCatalogBatchState(plan);
    plan.items[0].permissions.push('host.notification.show');
    plan.items[0].name = 'Changed';
    plan.skipped[0].reason = 'Changed';
    for (const item of initial.items) {
      Object.freeze(item.permissions);
      Object.freeze(item);
    }
    Object.freeze(initial.items);
    Object.freeze(initial);
    const running = startNextCatalogBatchItem(initial);
    const error = { code: 'PACKAGE_VERIFY_FAILED', message: '制品校验失败' };
    const finished = finishCatalogBatchItem(running, { status: 'failed', error });
    error.code = 'CHANGED';
    error.message = 'Changed';

    expect(initial.items[0].name).toBe('com.attson.codec');
    expect(initial.items[0].permissions).toEqual(['host.theme.read', 'host.file.save']);
    expect(initial.skipped[0].reason).toBe('目录已过期或当前系统无可用制品');
    expect(initial.items[0].status).toBe('pending');
    expect(running.items[0].status).toBe('running');
    expect(finished.items[0].error)
      .toEqual({ code: 'PACKAGE_VERIFY_FAILED', message: '制品校验失败' });
  });

  it('treats an empty or fully skipped plan as complete without starting an item', () => {
    const empty = createCatalogBatchState({ items: [], skipped: [] });
    const skipped = createCatalogBatchState(createCatalogBatchPlan([apps[3]], 'install', false));

    expect(summarizeCatalogBatch(empty)).toEqual({
      total: 0, pending: 0, running: 0, succeeded: 0, failed: 0, cancelled: 0, completed: 0,
      skipped: 0, done: true
    });
    expect(summarizeCatalogBatch(skipped)).toEqual({
      total: 0, pending: 0, running: 0, succeeded: 0, failed: 0, cancelled: 0, completed: 0,
      skipped: 1, done: true
    });
    expect(startNextCatalogBatchItem(empty)).toBe(empty);
    expect(startNextCatalogBatchItem(skipped)).toBe(skipped);
  });

  it('cancels queued items while preserving the active item until safe settlement', () => {
    const running = startNextCatalogBatchItem(createCatalogBatchState(createCatalogBatchPlan([
      catalogApp('A'), catalogApp('B'), catalogApp('C')
    ], 'install', false)));

    const cancelled = cancelPendingCatalogBatchItems(running);

    expect(cancelled.items.map((item) => item.status)).toEqual([
      'running', 'cancelled', 'cancelled'
    ]);
    expect(nextCatalogBatchItem(cancelled)).toBeNull();
    expect(summarizeCatalogBatch(cancelled)).toEqual({
      total: 3, pending: 0, running: 1, succeeded: 0, failed: 0, cancelled: 2,
      completed: 2, skipped: 0, done: false
    });

    const settled = finishCatalogBatchItem(cancelled, { status: 'cancelled' });
    expect(summarizeCatalogBatch(settled)).toEqual({
      total: 3, pending: 0, running: 0, succeeded: 0, failed: 0, cancelled: 3,
      completed: 3, skipped: 0, done: true
    });
  });
});
