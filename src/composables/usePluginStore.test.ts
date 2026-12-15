import { describe, expect, it, vi } from 'vitest';

import { useLastTool } from './useLastTool';
import { builtinTools } from '../builtinTools';
import { catalogToolGroup, usePluginStore } from './usePluginStore';
import type {
  CatalogSnapshot,
  InstalledPlugin,
  PluginApi,
  PluginOperationSnapshot
} from '../components/plugins/types';

const codec: InstalledPlugin = {
  appId: 'com.attson.codec',
  name: '编码转换',
  version: '0.1.0-alpha.0',
  publisherId: 'com.attson',
  publisherName: 'Attson',
  publisherKeyId: 'attool-p0-test',
  entry: 'ui/index.html',
  windows: {},
  permissions: ['host.theme.read'],
  enabled: true,
  installedAt: '2026-11-10T00:00:00Z'
};

const catalog: CatalogSnapshot = {
  rootSequence: 3,
  catalogSequence: 18,
  generatedAt: '2026-11-10T08:00:00Z',
  expiresAt: '2026-11-17T08:00:00Z',
  expired: false,
  apps: [
    {
      appId: codec.appId,
      name: '编码转换',
      description: 'Base64、URL、Unicode、Hex、Hash 与 JWT',
      publisherId: 'com.attson',
      publisherName: 'Attson',
      icon: 'codec',
      latestVersion: '1.1.0',
      publishedAt: '2026-11-10T07:00:00Z',
      notes: '新增一键复制转换结果',
      publisherKeyId: 'codec-2026-01',
      hostApiMin: '1.0.0',
      hostApiMax: '1.x',
      permissions: ['host.theme.read'],
      target: {
        os: 'linux',
        arch: 'x86_64',
        url: 'https://github.com/attsontools/atcodec/releases/download/v1.1.0/AT.Codec_1.1.0_linux_x86_64.atpkg',
        fileName: 'AT.Codec_1.1.0_linux_x86_64.atpkg',
        size: 4096,
        sha256: 'a'.repeat(64)
      }
    }
  ]
};

function catalogOperation(stage: PluginOperationSnapshot['stage']): PluginOperationSnapshot {
  return {
    operationId: 'operation-cancel',
    correlationId: 'correlation-cancel',
    appId: codec.appId,
    name: codec.name,
    version: '1.1.0',
    publisherId: codec.publisherId,
    publisherName: codec.publisherName,
    publisherKeyId: codec.publisherKeyId,
    entry: codec.entry,
    windows: {},
    permissions: codec.permissions,
    nativeService: null,
    stage,
    steps: ['download', stage],
    downloadedBytes: 64,
    totalBytes: 128,
    errorCode: null,
    message: null,
    finalAvailableVersion: codec.version
  };
}

describe('catalogToolGroup', () => {
  it('places Network in network navigation', () => {
    expect(catalogToolGroup('com.attson.network')).toBe('network');
  });
  it.each([
    'com.attson.codec',
    'com.attson.generator',
    'com.attson.time',
    'com.attson.json',
    'com.attson.clipboard',
    'com.attson.ai'
  ])('keeps the official utility app %s under utility navigation', (appId) => {
    expect(catalogToolGroup(appId)).toBe('utility');
  });

  it('falls back to utility navigation for an unknown app', () => {
    expect(catalogToolGroup('com.example.unknown')).toBe('utility');
  });
});

function fakeApi(): PluginApi {
  return {
    developerMode: vi.fn().mockResolvedValue(false),
    setDeveloperMode: vi.fn(),
    previewDevelopment: vi.fn(),
    previewDrop: vi.fn(),
    cancelDrop: vi.fn(),
    finishDevelopment: vi.fn(),
    stopDevelopment: vi.fn(),
    inspectPackage: vi.fn(),
    installPackage: vi.fn(),
    listInstalled: vi.fn().mockResolvedValue([{ ...codec }]),
    listNativeServiceStatuses: vi.fn().mockResolvedValue([]),
    listenNativeServiceStatuses: vi.fn().mockResolvedValue(() => {}),
    listHistory: vi.fn().mockResolvedValue([]),
    listCatalog: vi.fn().mockResolvedValue({ ...catalog }),
    refreshCatalog: vi.fn().mockResolvedValue({ ...catalog }),
    getCatalogDownloadSettings: vi.fn().mockResolvedValue({
      mode: 'auto', acceleratorUrl: 'https://gh-proxy.com'
    }),
    updateCatalogDownloadSettings: vi.fn(async (settings) => settings),
    installCatalogApp: vi.fn(),
    updateCatalogApp: vi.fn(),
    completeCatalogInstall: vi.fn(),
    failCatalogInstall: vi.fn(),
    cancelCatalogInstall: vi.fn(),
    getOperation: vi.fn(),
    getLatestOperation: vi.fn().mockResolvedValue(null),
    getLatestOperations: vi.fn().mockResolvedValue([]),
    listenOperations: vi.fn().mockResolvedValue(() => {}),
    confirmPluginLaunch: vi.fn(),
    rollbackPluginLaunch: vi.fn(),
    setEnabled: vi.fn().mockResolvedValue(undefined),
    uninstall: vi.fn().mockResolvedValue(undefined)
  };
}

describe('usePluginStore', () => {
  it('loads and persists Catalog download settings through the host API', async () => {
    const api = fakeApi();
    const store = usePluginStore(api);
    await store.load();

    expect(store.catalogDownloadSettings.value).toEqual({
      mode: 'auto', acceleratorUrl: 'https://gh-proxy.com'
    });

    await store.updateCatalogDownloadSettings({
      mode: 'direct', acceleratorUrl: 'https://mirror.example.com/github'
    });

    expect(api.updateCatalogDownloadSettings).toHaveBeenCalledWith({
      mode: 'direct', acceleratorUrl: 'https://mirror.example.com/github'
    });
    expect(store.catalogDownloadSettings.value).toEqual({
      mode: 'direct', acceleratorUrl: 'https://mirror.example.com/github'
    });
  });

  it('forwards Catalog cancellation and applies the returned operation state', async () => {
    const api = fakeApi();
    const cancelled = catalogOperation('error');
    cancelled.errorCode = 'PLUGIN_OPERATION_CANCELLED';
    vi.mocked(api.cancelCatalogInstall).mockResolvedValue(cancelled);
    const store = usePluginStore(api);

    await store.cancelCatalogInstall(cancelled.operationId);

    expect(api.cancelCatalogInstall).toHaveBeenCalledWith(cancelled.operationId);
    expect(store.operationForApp(cancelled.appId)).toEqual(cancelled);
  });

  it.each([
    { installed: true, enabled: true, expected: 'plugin:com.attson.image' },
    { installed: true, enabled: false, expected: null },
    { installed: false, enabled: false, expected: null }
  ])('restores historical Image navigation only when installed=$installed and enabled=$enabled', async ({ installed, enabled, expected }) => {
    const api = fakeApi();
    const image = { ...codec, appId: 'com.attson.image', name: 'Image', enabled };
    vi.mocked(api.listInstalled).mockResolvedValue(installed ? [image] : []);
    vi.mocked(api.listCatalog).mockResolvedValue({ ...catalog, apps: [{ ...catalog.apps[0]!, appId: image.appId, icon: 'image' }] });
    const store = usePluginStore(api);
    const { lastToolId } = useLastTool({ getItem: () => 'image', setItem: () => {} });

    await store.load();

    const tools = [...builtinTools, ...store.navigationTools.value];
    const restored = tools.find((tool) => tool.id === lastToolId.value && tool.status === 'ready');
    expect(restored?.id ?? null).toBe(expected);
    if (expected) expect(restored).toMatchObject({ source: 'plugin', pluginAppId: 'com.attson.image', icon: 'image', group: 'edit' });
    expect(api.installCatalogApp).not.toHaveBeenCalled();
    expect(api.installPackage).not.toHaveBeenCalled();
  });


  it('shows Image in the edit group only while installed and enabled', async () => {
    const image = { ...codec, appId: 'com.attson.image', name: 'AT.Image' };
    const api = fakeApi();
    vi.mocked(api.listInstalled).mockResolvedValue([image]);
    vi.mocked(api.listCatalog).mockResolvedValue({
      ...catalog,
      apps: [{ ...catalog.apps[0], appId: image.appId, name: image.name, icon: 'image' }]
    });
    const store = usePluginStore(api);
    await store.load();

    expect(store.navigationTools.value).toEqual([expect.objectContaining({
      id: 'plugin:com.attson.image', name: '图片工具', icon: 'image', group: 'edit'
    })]);
    await store.setEnabled(image.appId, false);
    expect(store.navigationTools.value).toEqual([]);
    await store.setEnabled(image.appId, true);
    expect(store.navigationTools.value).toHaveLength(1);
    await store.uninstall(image.appId, false);
    expect(store.navigationTools.value).toEqual([]);
    expect(api.installCatalogApp).not.toHaveBeenCalled();
  });

  it('uses the localized Image name in navigation without an available Catalog', async () => {
    const image = { ...codec, appId: 'com.attson.image', name: 'AT.Image' };
    const api = fakeApi();
    vi.mocked(api.listInstalled).mockResolvedValue([image]);
    vi.mocked(api.listCatalog).mockRejectedValue(new Error('offline'));
    const store = usePluginStore(api);

    await store.load();

    expect(store.navigationTools.value[0].name).toBe('图片工具');
    expect(store.apps.value[0].name).toBe('AT.Image');
  });

  it('keeps the newest native service status from snapshots and events', async () => {
    const api = fakeApi();
    let statusListener: (status: {
      appId: string;
      state: 'connecting' | 'connected' | 'recovering' | 'unavailable' | 'disconnected';
      errorCode: string | null;
      message: string | null;
      correlationId: string | null;
      updatedAt: number;
    }) => void = () => {};
    vi.mocked(api.listNativeServiceStatuses).mockResolvedValue([{
      appId: codec.appId,
      state: 'unavailable',
      errorCode: 'NATIVE_SERVICE_START_FAILED',
      message: 'Native service failed to start',
      correlationId: 'correlation-old',
      updatedAt: 10
    }]);
    vi.mocked(api.listenNativeServiceStatuses).mockImplementation(async (listener) => {
      statusListener = listener;
      return () => {};
    });
    const store = usePluginStore(api);

    await store.load();
    statusListener({
      appId: codec.appId,
      state: 'connected',
      errorCode: null,
      message: null,
      correlationId: 'correlation-new',
      updatedAt: 20
    });
    statusListener({
      appId: codec.appId,
      state: 'unavailable',
      errorCode: 'STALE',
      message: 'stale',
      correlationId: 'correlation-stale',
      updatedAt: 15
    });

    expect(store.nativeServiceStatuses.value.get(codec.appId)).toMatchObject({
      state: 'connected',
      correlationId: 'correlation-new',
      updatedAt: 20
    });
  });

  it('keeps a disabled plugin in management but removes it from navigation', async () => {
    const api = fakeApi();
    const store = usePluginStore(api);
    await store.load();

    expect(store.navigationTools.value.map((tool) => tool.id)).toEqual([
      'plugin:com.attson.codec'
    ]);

    await store.setEnabled('com.attson.codec', false);

    expect(api.setEnabled).toHaveBeenCalledWith('com.attson.codec', false);
    expect(store.apps.value).toHaveLength(1);
    expect(store.apps.value[0].enabled).toBe(false);
    expect(store.navigationTools.value).toEqual([]);
  });

  it('groups enabled download plugins under download navigation', async () => {
    const api = fakeApi();
    vi.mocked(api.listInstalled).mockResolvedValue([
      { ...codec, appId: 'com.attson.aria2', name: '下载工具' },
      { ...codec, appId: 'com.attson.video', name: '视频链接抽取' }
    ]);
    const store = usePluginStore(api);

    await store.load();

    expect(store.navigationTools.value.map((tool) => tool.group)).toEqual([
      'download',
      'download'
    ]);
    expect(store.navigationTools.value[0]).toMatchObject({
      id: 'plugin:com.attson.aria2',
      name: '下载工具'
    });
  });

  it('groups enabled editing plugins under edit navigation', async () => {
    const api = fakeApi();
    vi.mocked(api.listInstalled).mockResolvedValue([
      { ...codec, appId: 'com.attson.text', name: '文本工具' },
      { ...codec, appId: 'com.attson.template', name: '主图模板' }
    ]);
    const store = usePluginStore(api);

    await store.load();

    expect(store.navigationTools.value.map((tool) => tool.group)).toEqual([
      'edit',
      'edit'
    ]);
  });

  it('groups the enabled HTTP plugin under network navigation', async () => {
    const api = fakeApi();
    vi.mocked(api.listInstalled).mockResolvedValue([
      { ...codec, appId: 'com.attson.http', name: 'HTTP 请求' }
    ]);
    const store = usePluginStore(api);

    await store.load();

    expect(store.navigationTools.value[0].group).toBe('network');
  });

  it('does not report a completed install as failed when history refresh fails', async () => {
    const api = fakeApi();
    vi.mocked(api.installPackage).mockResolvedValue({ ...codec });
    vi.mocked(api.listHistory).mockRejectedValue(new Error('history unavailable'));
    const store = usePluginStore(api);

    await expect(store.install('/tmp/codec.atpkg')).resolves.toEqual(codec);
    expect(store.apps.value).toEqual([codec]);
  });

  it('does not report a completed state change as failed when history refresh fails', async () => {
    const api = fakeApi();
    const store = usePluginStore(api);
    await store.load();
    vi.mocked(api.listHistory).mockRejectedValue(new Error('history unavailable'));

    await expect(store.setEnabled(codec.appId, false)).resolves.toBeUndefined();
    expect(store.apps.value[0].enabled).toBe(false);
  });

  it('does not report a completed uninstall as failed when history refresh fails', async () => {
    const api = fakeApi();
    const store = usePluginStore(api);
    await store.load();
    vi.mocked(api.listHistory).mockRejectedValue(new Error('history unavailable'));

    await expect(store.uninstall(codec.appId, false)).resolves.toBeUndefined();
    expect(store.apps.value).toEqual([]);
  });

  it('loads the cached catalog and merges the installed version', async () => {
    const store = usePluginStore(fakeApi());

    await store.load();

    expect(store.catalogApps.value).toHaveLength(1);
    expect(store.catalogApps.value[0]).toMatchObject({
      name: '编码转换',
      latestVersion: '1.1.0',
      installedVersion: '0.1.0-alpha.0'
    });
  });

  it('uses the catalog business icon for installed app navigation', async () => {
    const store = usePluginStore(fakeApi());

    await store.load();

    expect(store.navigationTools.value[0].icon).toBe('hash');
  });

  it('updates fallback navigation icons after the catalog is refreshed', async () => {
    const api = fakeApi();
    vi.mocked(api.listCatalog).mockResolvedValue(null);
    const store = usePluginStore(api);

    await store.load();
    expect(store.navigationTools.value[0].icon).toBe('apps');

    await store.refreshCatalog();
    expect(store.navigationTools.value[0].icon).toBe('hash');
  });

  it('maps only supported catalog icons and falls back for unknown apps', async () => {
    const api = fakeApi();
    const icons = [
      ['codec', 'hash'],
      ['type', 'type'],
      ['dice', 'dice'],
      ['clock', 'clock'],
      ['code', 'code'],
      ['http', 'send'],
      ['clipboard', 'clipboard'],
      ['wifi', 'wifi'],
      ['chat', 'chat'],
      ['layout', 'layout'],
      ['video', 'video']
    ] as const;
    vi.mocked(api.listInstalled).mockResolvedValue([
      ...icons.map(([icon], index) => ({
        ...codec,
        appId: `com.attson.${icon}`,
        name: icon,
        installedAt: `2026-11-10T00:00:0${index}Z`
      })),
      { ...codec, appId: 'com.example.unknown', name: 'Unknown' }
    ]);
    vi.mocked(api.listCatalog).mockResolvedValue({
      ...catalog,
      apps: icons.map(([icon], index) => ({
        ...catalog.apps[0],
        appId: `com.attson.${icon}`,
        name: icon,
        icon,
        publishedAt: `2026-11-10T07:00:0${index}Z`
      }))
    });
    const store = usePluginStore(api);

    await store.load();

    expect(store.navigationTools.value.map((tool) => tool.icon)).toEqual([
      ...icons.map(([, expected]) => expected),
      'apps'
    ]);
  });

  it('loads installed apps when operation event subscription is unavailable', async () => {
    const api = fakeApi();
    vi.mocked(api.listenOperations).mockRejectedValue(new Error('event bridge unavailable'));
    const store = usePluginStore(api);

    await store.load();

    expect(store.apps.value).toEqual([codec]);
    expect(store.catalog.value?.catalogSequence).toBe(18);
    expect(store.error.value).toMatchObject({
      code: 'PLUGIN_UNKNOWN_ERROR',
      message: 'Error: event bridge unavailable'
    });
  });

  it('restores the latest persisted operation when the management page reloads', async () => {
    const api = fakeApi();
    const persisted: PluginOperationSnapshot = {
      operationId: 'operation-refresh',
      correlationId: 'correlation-refresh',
      appId: codec.appId,
      name: codec.name,
      version: '1.1.0',
      publisherId: codec.publisherId,
      publisherName: codec.publisherName,
      publisherKeyId: codec.publisherKeyId,
      entry: codec.entry,
      windows: {},
      permissions: codec.permissions,
      nativeService: null,
      stage: 'health-check' as const,
      steps: ['download', 'verify', 'staging', 'health-check'],
      downloadedBytes: 4096,
      totalBytes: 4096,
      errorCode: null,
      message: null,
      finalAvailableVersion: codec.version
    };
    vi.mocked(api.getLatestOperations).mockResolvedValue([persisted]);
    const store = usePluginStore(api);

    await store.load();

    expect(store.operation.value).toEqual(persisted);
  });

  it('restores the latest persisted operation for each application', async () => {
    const codecOperation: PluginOperationSnapshot = {
      operationId: 'operation-codec',
      correlationId: 'correlation-codec',
      appId: codec.appId,
      name: codec.name,
      version: '1.1.0',
      publisherId: codec.publisherId,
      publisherName: codec.publisherName,
      publisherKeyId: codec.publisherKeyId,
      entry: codec.entry,
      windows: {},
      permissions: codec.permissions,
      nativeService: null,
      stage: 'download',
      steps: ['download'],
      downloadedBytes: 1024,
      totalBytes: 4096,
      errorCode: null,
      message: null,
      finalAvailableVersion: codec.version
    };
    const clipboardOperation: PluginOperationSnapshot = {
      ...codecOperation,
      operationId: 'operation-clipboard',
      correlationId: 'correlation-clipboard',
      appId: 'com.attson.clipboard',
      name: '剪贴板',
      version: '1.0.6',
      stage: 'verify',
      steps: ['download', 'verify'],
      downloadedBytes: 4096
    };
    const api = fakeApi();
    vi.mocked(api.getLatestOperations).mockResolvedValue([codecOperation, clipboardOperation]);
    const store = usePluginStore(api);

    await store.load();

    expect(store.operationForApp(codec.appId)).toEqual(codecOperation);
    expect(store.operationForApp('com.attson.clipboard')).toEqual(clipboardOperation);
    expect(store.operationIsActive(codec.appId)).toBe(false);
    expect(store.operationIsActive('com.attson.clipboard')).toBe(false);
  });

  it('keeps operation events independent for different applications', async () => {
    const api = fakeApi();
    let operationListener: (operation: PluginOperationSnapshot) => void = () => {};
    vi.mocked(api.listenOperations).mockImplementation(async (listener) => {
      operationListener = listener;
      return () => {};
    });
    const codecOperation: PluginOperationSnapshot = {
      operationId: 'operation-codec',
      correlationId: 'correlation-codec',
      appId: codec.appId,
      name: codec.name,
      version: '1.1.0',
      publisherId: codec.publisherId,
      publisherName: codec.publisherName,
      publisherKeyId: codec.publisherKeyId,
      entry: codec.entry,
      windows: {},
      permissions: codec.permissions,
      nativeService: null,
      stage: 'download',
      steps: ['download'],
      downloadedBytes: 1024,
      totalBytes: 4096,
      errorCode: null,
      message: null,
      finalAvailableVersion: codec.version
    };
    const clipboardOperation: PluginOperationSnapshot = {
      ...codecOperation,
      operationId: 'operation-clipboard',
      correlationId: 'correlation-clipboard',
      appId: 'com.attson.clipboard',
      name: '剪贴板',
      version: '1.0.6',
      stage: 'verify',
      steps: ['download', 'verify'],
      downloadedBytes: 4096
    };
    const store = usePluginStore(api);
    await store.load();

    operationListener(codecOperation);
    operationListener(clipboardOperation);

    expect(store.operationForApp(codec.appId)).toEqual(codecOperation);
    expect(store.operationForApp('com.attson.clipboard')).toEqual(clipboardOperation);
    expect(store.operationIsActive(codec.appId)).toBe(true);
    expect(store.operationIsActive('com.attson.clipboard')).toBe(true);

    operationListener({ ...codecOperation, stage: 'error', steps: ['download', 'error'] });

    expect(store.operationIsActive(codec.appId)).toBe(false);
    expect(store.operationIsActive('com.attson.clipboard')).toBe(true);
  });

  it('preserves the cached catalog when refresh fails', async () => {
    const api = fakeApi();
    const store = usePluginStore(api);
    await store.load();
    vi.mocked(api.refreshCatalog).mockRejectedValue({
      code: 'CATALOG_SIGNATURE_INVALID',
      message: 'Catalog signature verification failed',
      correlationId: 'catalog-correlation'
    });

    await expect(store.refreshCatalog()).rejects.toMatchObject({
      code: 'CATALOG_SIGNATURE_INVALID'
    });
    expect(store.catalog.value?.catalogSequence).toBe(18);
    expect(store.catalogError.value).toMatchObject({
      code: 'CATALOG_SIGNATURE_INVALID',
      correlationId: 'catalog-correlation'
    });
  });

  it('keeps a remote install out of navigation until health check activation completes', async () => {
    const api = fakeApi();
    const pending: PluginOperationSnapshot = {
      operationId: 'operation-1',
      correlationId: 'correlation-1',
      appId: codec.appId,
      name: codec.name,
      version: codec.version,
      publisherId: codec.publisherId,
      publisherName: codec.publisherName,
      publisherKeyId: codec.publisherKeyId,
      entry: codec.entry,
      windows: {},
      permissions: codec.permissions,
      nativeService: null,
      stage: 'health-check' as const,
      steps: ['download', 'verify', 'staging', 'health-check'],
      downloadedBytes: 4096,
      totalBytes: 4096,
      errorCode: null,
      message: null,
      finalAvailableVersion: null
    };
    vi.mocked(api.listInstalled).mockResolvedValue([]);
    vi.mocked(api.installCatalogApp).mockResolvedValue(pending);
    vi.mocked(api.completeCatalogInstall).mockResolvedValue({
      operation: { ...pending, stage: 'complete', steps: [...pending.steps, 'complete'] },
      installed: codec
    });
    const store = usePluginStore(api);
    await store.load();

    await store.installCatalog(codec.appId, codec.permissions);
    expect(store.navigationTools.value).toEqual([]);
    expect(store.operation.value?.stage).toBe('health-check');
    expect(store.operationForApp(codec.appId)?.stage).toBe('health-check');

    await store.completeCatalogInstall('operation-1');
    expect(store.operationForApp(codec.appId)?.stage).toBe('complete');
    expect(store.navigationTools.value.map((tool) => tool.id)).toEqual([
      'plugin:com.attson.codec'
    ]);
  });

  it('reconciles active state with the exact backend operation after an activation failure without a delivered event', async () => {
    const api = fakeApi();
    const pending: PluginOperationSnapshot = {
      operationId: 'operation-1', correlationId: 'correlation-1',
      appId: codec.appId, name: codec.name, version: codec.version,
      publisherId: codec.publisherId, publisherName: codec.publisherName,
      publisherKeyId: codec.publisherKeyId, entry: codec.entry, windows: {},
      permissions: codec.permissions, nativeService: null, stage: 'health-check',
      steps: ['download', 'verify', 'staging', 'health-check'],
      downloadedBytes: 4096, totalBytes: 4096, errorCode: null, message: null,
      finalAvailableVersion: null
    };
    const failure = { code: 'PLUGIN_ACTIVATION_FAILED', message: 'activation failed', correlationId: pending.correlationId };
    const terminal: PluginOperationSnapshot = {
      ...pending, stage: 'error', steps: [...pending.steps, 'activate', 'error'],
      errorCode: failure.code, message: failure.message
    };
    vi.mocked(api.installCatalogApp).mockResolvedValue(pending);
    vi.mocked(api.completeCatalogInstall).mockRejectedValue(failure);
    vi.mocked(api.getOperation).mockImplementation(async (operationId) => {
      if (operationId !== pending.operationId) throw new Error('Wrong operation requested');
      return terminal;
    });
    const store = usePluginStore(api);
    await store.installCatalog(codec.appId, codec.permissions);
    await expect(store.completeCatalogInstall(pending.operationId)).rejects.toEqual(failure);
    expect(store.operationIsActive(codec.appId)).toBe(true);

    expect(await store.getOperation(pending.operationId)).toEqual(terminal);
    expect(store.operationForApp(codec.appId)).toEqual(terminal);
    expect(store.operationIsActive(codec.appId)).toBe(false);
    expect(store.error.value).toEqual(failure);
  });

  it('starts an upgrade with no added permissions without replacing the current version', async () => {
    const api = fakeApi();
    const pending: PluginOperationSnapshot = {
      operationId: 'operation-update',
      correlationId: 'correlation-update',
      appId: codec.appId,
      name: codec.name,
      version: '1.1.0',
      publisherId: codec.publisherId,
      publisherName: codec.publisherName,
      publisherKeyId: codec.publisherKeyId,
      entry: codec.entry,
      windows: {},
      permissions: codec.permissions,
      nativeService: null,
      stage: 'health-check' as const,
      steps: ['download', 'verify', 'staging', 'health-check'],
      downloadedBytes: 4096,
      totalBytes: 4096,
      errorCode: null,
      message: null,
      finalAvailableVersion: codec.version
    };
    vi.mocked(api.updateCatalogApp).mockResolvedValue(pending);
    const store = usePluginStore(api);
    await store.load();

    await store.updateCatalog(codec.appId, []);

    expect(api.updateCatalogApp).toHaveBeenCalledWith(codec.appId, []);
    expect(store.apps.value[0].version).toBe(codec.version);
    expect(store.operation.value).toEqual(pending);
    expect(store.operationForApp(codec.appId)).toEqual(pending);
  });

  it('replaces the current navigation version after automatic rollback', async () => {
    const api = fakeApi();
    const rolledBack = { ...codec, version: '0.1.0-alpha.0' };
    const store = usePluginStore(api);
    await store.load();

    store.replaceInstalled({ ...codec, version: '1.1.0' });
    store.replaceInstalled(rolledBack);

    expect(store.apps.value).toEqual([rolledBack]);
    expect(store.navigationTools.value[0].name).toBe('编码转换');
  });
});

describe('development installations', () => {
  it('keeps both routes while replacing only the development build, then hides it on shutdown', async () => {
    const api = fakeApi();
    const store = usePluginStore(api);
    const dev = { ...codec, appId: `dev_${'a'.repeat(64)}_${codec.appId}` };
    const next = { ...dev, appId: `dev_${'b'.repeat(64)}_${codec.appId}` };
    vi.mocked(api.listInstalled).mockResolvedValue([codec, dev]);
    await store.load();
    expect(store.navigationTools.value.map(tool => tool.group)).toEqual(['utility', 'development']);
    expect(store.navigationTools.value[1]?.name).toContain('DEV');
    store.replaceInstalled(next);
    expect(store.apps.value.map(app => app.appId)).toEqual([codec.appId, next.appId]);
    vi.mocked(api.listInstalled).mockResolvedValue([codec]);
    await store.setDeveloperMode(false);
    expect(store.apps.value).toEqual([codec]);
    expect(store.developerMode.value).toBe(false);
  });
});

it('discards the one-use development approval before an ordinary local preview', async () => {
  const api = fakeApi();
  const store = usePluginStore(api);
  const pkg = { ...codec, targetOs: 'linux', targetArch: 'x86_64', hostApiMin: '1.0.0', hostApiMax: '1.x', files: {} };
  vi.mocked(api.previewDevelopment).mockResolvedValue({ token: 'single', package: pkg, digest: 'a'.repeat(64) });
  vi.mocked(api.inspectPackage).mockResolvedValue({ ...pkg, name: 'Official' });
  await store.inspectDevelopment('test.atpkg');
  await store.inspect('official.atpkg');
  expect(api.finishDevelopment).toHaveBeenCalledWith('single', false);
  expect(store.developmentPreview.value).toBeNull();
  expect(store.preview.value?.name).toBe('Official');
});

it('uses the verified drop type for confirmation, without installing on drop', async () => {
  const api = fakeApi();
  const store = usePluginStore(api);
  const pkg = { ...codec, targetOs: 'linux', targetArch: 'x86_64', hostApiMin: '1.0.0', hostApiMax: '1.x', files: {} };
  const file = new File(['example'], 'same-name.atpkg');
  const preview = { token: 'single', package: pkg, digest: 'a'.repeat(64) };
  vi.mocked(api.previewDrop).mockResolvedValueOnce({ kind: 'development', preview })
    .mockResolvedValueOnce({ kind: 'official', ticket: 'official', package: pkg });
  expect(await store.inspectDrop(file)).toBe(file.name);
  expect(store.dropProgress.value).toBeNull();
  expect(store.developmentPreview.value).toEqual(preview);
  await store.finishDevelopment(false);
  expect(await store.inspectDrop(file)).toBe('official');
  expect(store.preview.value).toEqual(pkg);
  expect(store.developmentPreview.value).toBeNull();
  expect(api.installPackage).not.toHaveBeenCalled();
  expect(api.finishDevelopment).toHaveBeenCalledExactlyOnceWith('single', false);
});

it('keeps a file picker inspection from replacing a drop in progress after navigation', async () => {
  const api = fakeApi();
  const store = usePluginStore(api);
  const pkg = { ...codec, targetOs: 'linux', targetArch: 'x86_64', hostApiMin: '1.0.0', hostApiMax: '1.x', files: {} };
  vi.mocked(api.previewDrop).mockResolvedValue({ kind: 'official', ticket: 'drop-id', package: pkg });
  const pending = store.inspectDrop(new File(['app'], 'app.atpkg'));
  await expect(store.inspect('/other.atpkg')).rejects.toThrow();
  expect(api.inspectPackage).not.toHaveBeenCalled();
  await pending;
  await store.discardPreview();
  expect(api.cancelDrop).toHaveBeenCalledWith('drop-id');
  expect(store.preview.value).toBeNull();
});

it('shows the dropped file immediately, keeps feedback through verification and clears it on failure', async () => {
  const api = fakeApi();
  const store = usePluginStore(api);
  const file = new File(['abcd'], 'image.atpkg');
  let receive!: (bytes: number) => void;
  let fail!: (reason: Error) => void;
  vi.mocked(api.previewDrop).mockImplementation((_file, onRead) => new Promise((_, reject) => {
    receive = onRead;
    fail = reject;
  }));
  const pending = store.inspectDrop(file);
  expect(store.dropProgress.value).toEqual({ name: file.name, size: 4, received: 0 });
  receive(2);
  expect(store.dropProgress.value?.received).toBe(2);
  receive(4);
  expect(store.dropProgress.value?.received).toBe(4);
  expect(store.preview.value).toBeNull();
  fail(new Error('invalid package'));
  await expect(pending).rejects.toThrow('invalid package');
  expect(store.dropProgress.value).toBeNull();
  expect(store.error.value?.message).toContain('invalid package');
});
