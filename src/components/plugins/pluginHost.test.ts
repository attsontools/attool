import { describe, expect, it, vi } from 'vitest';

import { AppActivationError, createAppActivationCoordinator } from './appActivation';
import { createPluginHostSession, type HostMessagePort, type HostRpcMessage } from './pluginHost';
import type { InstalledPlugin } from './types';

class FakePort implements HostMessagePort {
  onmessage: ((event: MessageEvent<HostRpcMessage>) => void) | null = null;
  onPost: (() => void) | null = null;
  sent: HostRpcMessage[] = [];
  start() {}
  close() {}
  postMessage(message: HostRpcMessage) {
    this.sent.push(message);
    this.onPost?.();
  }
  receive(message: HostRpcMessage) {
    this.onmessage?.({ data: message } as MessageEvent<HostRpcMessage>);
  }
}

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

const http: InstalledPlugin = {
  ...codec,
  appId: 'com.attson.http',
  name: 'HTTP request',
  permissions: ['host.file.save', 'host.http.request', 'host.http.stream', 'host.http.data'],
  nativeService: {
    entry: 'native/athttp-service',
    version: '0.1.0-alpha.0',
    sha256: 'a'.repeat(64),
    protocolVersion: 1,
    lifecycle: 'onDemand'
  }
};

const aria2: InstalledPlugin = {
  ...codec,
  appId: 'com.attson.aria2',
  name: 'Aria2 下载',
  permissions: ['host.download.tasks'],
  nativeService: {
    entry: 'native/ataria2-service',
    version: '0.1.0-alpha.0',
    sha256: 'b'.repeat(64),
    protocolVersion: 1,
    lifecycle: 'onDemand'
  }
};

const template: InstalledPlugin = {
  ...codec,
  appId: 'com.attson.template',
  name: '主图模板',
  permissions: ['host.template.project'],
  nativeService: {
    entry: 'native/attemplate-service',
    version: '0.1.0-alpha.0',
    sha256: 'c'.repeat(64),
    protocolVersion: 1,
    lifecycle: 'onDemand'
  }
};

const video: InstalledPlugin = {
  ...codec,
  appId: 'com.attson.video',
  name: '视频链接抽取',
  permissions: [
    'host.app.activate',
    'host.clipboard.write',
    'host.external.open',
    'host.video.extract'
  ],
  nativeService: {
    entry: 'native/atvideo-service',
    version: '0.1.0-alpha.0',
    sha256: 'e'.repeat(64),
    protocolVersion: 1,
    lifecycle: 'onDemand'
  }
};

const network: InstalledPlugin = {
  ...codec,
  appId: 'com.attson.network',
  name: '网络工具',
  permissions: ['host.network.diagnostics'],
  nativeService: {
    entry: 'native/atnetwork-service',
    version: '0.1.0-alpha.0',
    sha256: 'f'.repeat(64),
    protocolVersion: 1,
    lifecycle: 'onDemand'
  }
};

const ai: InstalledPlugin = {
  ...codec,
  appId: 'com.attson.ai',
  name: 'AI 助手',
  permissions: ['host.ai.chat'],
  nativeService: {
    entry: 'native/atai-service',
    version: '0.1.0-alpha.0',
    sha256: '1'.repeat(64),
    protocolVersion: 1,
    lifecycle: 'background'
  }
};

const clipboard: InstalledPlugin = {
  ...codec,
  appId: 'com.attson.clipboard',
  name: 'Clipboard',
  windows: {
    history: { entry: 'ui/history.html', presentation: 'bottomPanel' },
    preview: { entry: 'ui/preview.html', presentation: 'centeredDialog' }
  },
  permissions: ['host.ui.auxiliary', 'host.clipboard.history'],
  nativeService: {
    entry: 'native/atclipboard-service',
    version: '0.1.0-alpha.0',
    sha256: 'd'.repeat(64),
    protocolVersion: 1,
    lifecycle: 'background'
  }
};

function request(id: string, method: string, params: unknown = {}): HostRpcMessage {
  return {
    jsonrpc: '2.0',
    id,
    apiVersion: '1.0',
    appId: codec.appId,
    method,
    params
  };
}

async function flush() {
  await new Promise((resolve) => setTimeout(resolve, 0));
}

describe('plugin host session', () => {
  it('delivers a queued Video download batch to Aria2 after navigation closes the source session', async () => {
    const sourcePort = new FakePort();
    const targetPort = new FakePort();
    const navigate = vi.fn(() => source.terminate());
    const coordinator = createAppActivationCoordinator({
      resolveTarget: () => ({ installed: true, enabled: true, available: true }),
      navigate,
      createId: () => 'video-download-1'
    });
    const source = createPluginHostSession({
      app: video,
      port: sourcePort,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      activateApp: coordinator.accept
    });
    const payload = {
      version: 1, kind: 'download.urls',
      urls: ['https://example.com/video.mp4', 'https://example.com/audio.m4a']
    };
    sourcePort.receive({
      jsonrpc: '2.0', id: 'handshake', apiVersion: '2.0', appId: video.appId,
      method: 'host.handshake', params: {}
    });
    await flush();
    sourcePort.receive({
      jsonrpc: '2.0', id: 'send', apiVersion: '2.0', appId: video.appId,
      method: 'host.app.activate', params: { appId: aria2.appId, payload }
    });
    await flush();
    expect(sourcePort.sent.at(-1)).toMatchObject({
      id: 'send', result: { accepted: true, activationId: 'video-download-1' }
    });
    expect(sourcePort.onmessage).toBeNull();
    expect(navigate).toHaveBeenCalledWith('plugin:com.attson.aria2');
    expect(coordinator.pendingCount(aria2.appId)).toBe(1);

    const target = createPluginHostSession({
      app: aria2,
      port: targetPort,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      onHandshake: () => coordinator.registerTarget(aria2.appId, target.notifyAppActivated)
    });
    targetPort.receive({
      jsonrpc: '2.0', id: 'handshake', apiVersion: '2.0', appId: aria2.appId,
      method: 'host.handshake', params: {}
    });
    await flush();
    expect(targetPort.sent.at(-1)).toMatchObject({
      method: 'host.app.activated',
      params: { activationId: 'video-download-1', sourceAppId: video.appId, payload }
    });
    expect(coordinator.pendingCount(aria2.appId)).toBe(0);
    coordinator.registerTarget(aria2.appId, target.notifyAppActivated);
    expect(targetPort.sent.filter((message) => 'method' in message && message.method === 'host.app.activated'))
      .toHaveLength(1);
    target.terminate();
  });

  it('posts app activation acceptance before navigation and notifies a main target session', async () => {
    const port = new FakePort();
    const sequence: string[] = [];
    const activateApp = vi.fn(async () => ({
      result: { accepted: true as const, activationId: 'activation-1' },
      commit: () => sequence.push('commit'),
      discard: vi.fn()
    }));
    port.onPost = () => sequence.push('response');
    const session = createPluginHostSession({
      app: video,
      port,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      activateApp,
      requestNativeService: vi.fn()
    });
    const videoRequest = (id: string, method: string, params: unknown = {}): HostRpcMessage => ({
      jsonrpc: '2.0', id, apiVersion: '2.0', appId: video.appId, method, params
    });

    port.receive(videoRequest('1', 'host.handshake'));
    await flush();
    sequence.length = 0;
    port.receive(videoRequest('2', 'host.app.activate', {
      appId: 'com.attson.aria2',
      payload: { version: 1, kind: 'download.urls', urls: ['https://example.com/a.mp4'] }
    }));
    await flush();

    expect(activateApp).toHaveBeenCalledWith({
      sourceAppId: video.appId,
      targetAppId: 'com.attson.aria2',
      payload: { version: 1, kind: 'download.urls', urls: ['https://example.com/a.mp4'] }
    });
    expect(port.sent.at(-1)).toMatchObject({
      id: '2', result: { accepted: true, activationId: 'activation-1' }
    });
    expect(sequence).toEqual(['response', 'commit']);

    session.notifyAppActivated({
      activationId: 'activation-target',
      sourceAppId: video.appId,
      payload: { version: 1, kind: 'download.urls', urls: ['https://example.com/b.mp4'] }
    });
    expect(port.sent.at(-1)).toMatchObject({
      method: 'host.app.activated',
      params: {
        activationId: 'activation-target',
        sourceAppId: video.appId,
        payload: { version: 1, kind: 'download.urls', urls: ['https://example.com/b.mp4'] }
      }
    });
  });

  it('rejects unauthorized, oversized and unavailable app activations', async () => {
    const invoke = async (app: InstalledPlugin, payload: unknown, activateApp = vi.fn()) => {
      const port = new FakePort();
      createPluginHostSession({
        app,
        port,
        theme: () => 'dark',
        notify: vi.fn(),
        saveFile: vi.fn(),
        activateApp,
        requestNativeService: vi.fn()
      });
      const send = (id: string, method: string, params: unknown = {}): HostRpcMessage => ({
        jsonrpc: '2.0',
        id,
        apiVersion: app.nativeService ? '2.0' : '1.0',
        appId: app.appId,
        method,
        params
      });
      port.receive(send('handshake', 'host.handshake'));
      await flush();
      port.receive(send('activate', 'host.app.activate', {
        appId: 'com.attson.aria2', payload
      }));
      await flush();
      return { response: port.sent.at(-1), activateApp };
    };

    const unauthorized = await invoke(codec, {});
    expect(unauthorized.response).toMatchObject({
      error: { data: { code: 'HOST_PERMISSION_DENIED' } }
    });
    expect(unauthorized.activateApp).not.toHaveBeenCalled();

    const oversized = await invoke(video, { data: 'x'.repeat(64 * 1024) });
    expect(oversized.response).toMatchObject({
      error: { data: { code: 'HOST_APP_ACTIVATION_PAYLOAD_TOO_LARGE' } }
    });
    expect(oversized.activateApp).not.toHaveBeenCalled();

    const disabled = await invoke(video, {}, vi.fn(async () => {
      throw new AppActivationError('HOST_APP_DISABLED', 'Target application is disabled');
    }));
    expect(disabled.response).toMatchObject({
      error: { data: { code: 'HOST_APP_DISABLED' } }
    });
  });

  it('discards an accepted activation when the source session closes before responding', async () => {
    const port = new FakePort();
    const discard = vi.fn();
    const session = createPluginHostSession({
      app: video,
      port,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      activateApp: vi.fn(async () => ({
        result: { accepted: true as const, activationId: 'activation-1' },
        commit: vi.fn(),
        discard
      })),
      requestNativeService: vi.fn()
    });
    const send = (id: string, method: string, params: unknown = {}): HostRpcMessage => ({
      jsonrpc: '2.0', id, apiVersion: '2.0', appId: video.appId, method, params
    });
    port.receive(send('1', 'host.handshake'));
    await flush();
    port.receive(send('2', 'host.app.activate', { appId: 'com.attson.aria2' }));
    session.terminate();
    await flush();

    expect(discard).toHaveBeenCalledOnce();
  });

  it('keeps activation commit actions isolated when an untrusted client reuses a request id', async () => {
    const port = new FakePort();
    const commits: string[] = [];
    const activateApp = vi.fn()
      .mockResolvedValueOnce({
        result: { accepted: true as const, activationId: 'activation-1' },
        commit: () => commits.push('first'),
        discard: vi.fn()
      })
      .mockResolvedValueOnce({
        result: { accepted: true as const, activationId: 'activation-2' },
        commit: () => commits.push('second'),
        discard: vi.fn()
      });
    createPluginHostSession({
      app: video,
      port,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      activateApp,
      requestNativeService: vi.fn()
    });
    const send = (method: string, params: unknown = {}): HostRpcMessage => ({
      jsonrpc: '2.0', id: 'same-id', apiVersion: '2.0', appId: video.appId, method, params
    });
    port.receive(send('host.handshake'));
    await flush();

    port.receive(send('host.app.activate', { appId: 'com.attson.aria2', payload: { index: 1 } }));
    port.receive(send('host.app.activate', { appId: 'com.attson.aria2', payload: { index: 2 } }));
    await flush();

    expect(commits).toEqual(['first', 'second']);
    expect(port.sent.filter((message) => 'id' in message && message.id === 'same-id')).toHaveLength(3);
  });

  it('writes text and opens only safe external HTTP URLs through independent permissions', async () => {
    const port = new FakePort();
    const copyText = vi.fn(async () => {});
    const openExternal = vi.fn(async () => {});
    createPluginHostSession({
      app: video,
      port,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      copyText,
      openExternal,
      requestNativeService: vi.fn()
    });
    const send = (id: string, method: string, params: unknown = {}): HostRpcMessage => ({
      jsonrpc: '2.0', id, apiVersion: '2.0', appId: video.appId, method, params
    });
    port.receive(send('1', 'host.handshake'));
    await flush();

    port.receive(send('2', 'host.clipboard.writeText', { text: 'https://example.com/a.mp4' }));
    await flush();
    expect(copyText).toHaveBeenCalledWith('https://example.com/a.mp4');
    expect(port.sent.at(-1)).toMatchObject({ id: '2', result: { copied: true } });

    port.receive(send('3', 'host.external.open', { url: 'https://example.com/watch?v=1' }));
    await flush();
    expect(openExternal).toHaveBeenCalledWith('https://example.com/watch?v=1');
    expect(port.sent.at(-1)).toMatchObject({ id: '3', result: { opened: true } });

    for (const [id, method, params] of [
      ['large', 'host.clipboard.writeText', { text: 'x'.repeat(1024 * 1024 + 1) }],
      ['credentials', 'host.external.open', { url: 'https://user:secret@example.com/video' }],
      ['scheme', 'host.external.open', { url: 'file:///etc/passwd' }]
    ] as const) {
      port.receive(send(id, method, params));
      await flush();
      expect(port.sent.at(-1)).toMatchObject({
        id, error: { data: { code: 'HOST_INVALID_PARAMS' } }
      });
    }
    expect(copyText).toHaveBeenCalledTimes(1);
    expect(openExternal).toHaveBeenCalledTimes(1);
  });

  it('routes only five video extraction methods with platform-scoped URLs and safe proxies', async () => {
    const port = new FakePort();
    const requestNativeService = vi.fn(async (method: string) => ({ method }));
    createPluginHostSession({
      app: video,
      port,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      requestNativeService
    });
    const send = (id: string, method: string, params: unknown = {}): HostRpcMessage => ({
      jsonrpc: '2.0', id, apiVersion: '2.0', appId: video.appId, method, params
    });
    port.receive(send('1', 'host.handshake'));
    await flush();

    const allowed = [
      ['video.douyin.resolve', { url: 'https://v.douyin.com/abc/' }],
      ['video.douyin.extract', { url: 'https://www.douyin.com/video/123' }],
      ['video.xhs.extract', { url: 'https://xhslink.com/a1b2' }],
      ['video.bilibili.extract', { url: 'https://www.bilibili.com/video/BV1xx' }],
      ['video.youtube.extract', {
        url: 'https://youtu.be/example', proxy: 'socks5://127.0.0.1:1080'
      }]
    ] as const;
    for (const [index, [method, params]] of allowed.entries()) {
      port.receive(send(String(index + 2), 'host.video.extract', { method, params }));
      await flush();
    }
    expect(requestNativeService.mock.calls).toEqual(allowed.map(([method, params]) => [method, params]));

    for (const [id, method, params, code] of [
      ['unknown', 'video.youtube.cookies', {}, 'HOST_VIDEO_METHOD_DENIED'],
      ['wrong-host', 'video.youtube.extract', { url: 'https://www.douyin.com/video/123' }, 'HOST_INVALID_PARAMS'],
      ['fake-host', 'video.youtube.extract', { url: 'https://www.youtube.com.evil/video' }, 'HOST_INVALID_PARAMS'],
      ['proxy-creds', 'video.youtube.extract', {
        url: 'https://youtu.be/example', proxy: 'http://user:secret@127.0.0.1:7890'
      }, 'HOST_INVALID_PARAMS'],
      ['extra-param', 'video.youtube.extract', {
        url: 'https://youtu.be/example', cookies: 'SID=secret'
      }, 'HOST_INVALID_PARAMS'],
      ['proxy-bytes', 'video.youtube.extract', {
        url: 'https://youtu.be/example', proxy: `http://127.0.0.1:7890/?q=${'中'.repeat(700)}`
      }, 'HOST_INVALID_PARAMS']
    ] as const) {
      port.receive(send(id, 'host.video.extract', { method, params }));
      await flush();
      expect(port.sent.at(-1)).toMatchObject({ id, error: { data: { code } } });
    }
    expect(requestNativeService).toHaveBeenCalledTimes(5);
  });

  it('routes only the three validated network diagnostics methods', async () => {
    const port = new FakePort();
    const requestNativeService = vi.fn(async (method: string) => ({ method }));
    createPluginHostSession({
      app: network,
      port,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      requestNativeService
    });
    const send = (id: string, params: unknown): HostRpcMessage => ({
      jsonrpc: '2.0', id, apiVersion: '2.0', appId: network.appId,
      method: 'host.network.diagnostics', params
    });
    port.receive({ ...send('1', {}), method: 'host.handshake' });
    await flush();

    const allowed = [
      ['network.ping', { host: 'example.com', count: 4, timeoutSeconds: 2 }],
      ['network.ports.check', { host: 'example.com', ports: '80,443,80', timeoutMs: 2000 }],
      ['network.dns.resolve', { host: '2001:db8::1' }]
    ] as const;
    for (const [index, [method, params]] of allowed.entries()) {
      port.receive(send(String(index + 2), { method, params }));
      await flush();
    }

    expect(requestNativeService.mock.calls).toEqual(
      allowed.map(([method, params]) => [method, params])
    );
  });

  it('rejects unauthorized, unknown, and malformed network diagnostics requests', async () => {
    const invoke = async (app: InstalledPlugin, id: string, params: unknown) => {
      const port = new FakePort();
      const requestNativeService = vi.fn();
      createPluginHostSession({
        app,
        port,
        theme: () => 'dark',
        notify: vi.fn(),
        saveFile: vi.fn(),
        requestNativeService
      });
      const send = (requestId: string, requestParams: unknown): HostRpcMessage => ({
        jsonrpc: '2.0', id: requestId, apiVersion: '2.0', appId: app.appId,
        method: 'host.network.diagnostics', params: requestParams
      });
      port.receive({ ...send('handshake', {}), method: 'host.handshake' });
      await flush();
      port.receive(send(id, params));
      await flush();
      return { response: port.sent.at(-1), requestNativeService };
    };

    const denied = await invoke(
      { ...network, permissions: [] },
      'permission',
      { method: 'network.dns.resolve', params: { host: 'example.com' } }
    );
    expect(denied.response).toMatchObject({
      id: 'permission', error: { data: { code: 'HOST_PERMISSION_DENIED' } }
    });
    expect(denied.requestNativeService).not.toHaveBeenCalled();

    const unknown = await invoke(
      network,
      'unknown',
      { method: 'network.process.spawn', params: {} }
    );
    expect(unknown.response).toMatchObject({
      id: 'unknown', error: { data: { code: 'HOST_NETWORK_METHOD_DENIED' } }
    });
    expect(unknown.requestNativeService).not.toHaveBeenCalled();

    const invalid = [
      { method: 'network.ping', params: { host: 'example.com', count: 4, timeoutSeconds: 2 }, extra: true },
      { method: 'network.ping', params: { host: 'example.com', count: 4, timeoutSeconds: 2, extra: true } },
      { method: 'network.ping', params: { host: '-example.com', count: 4, timeoutSeconds: 2 } },
      { method: 'network.ping', params: { host: 'bad host', count: 4, timeoutSeconds: 2 } },
      { method: 'network.ping', params: { host: 'x'.repeat(254), count: 4, timeoutSeconds: 2 } },
      { method: 'network.ping', params: { host: 'example.com', count: 0, timeoutSeconds: 2 } },
      { method: 'network.ping', params: { host: 'example.com', count: 21, timeoutSeconds: 2 } },
      { method: 'network.ping', params: { host: 'example.com', count: 4, timeoutSeconds: 31 } },
      { method: 'network.ports.check', params: { host: 'example.com', ports: '0', timeoutMs: 2000 } },
      { method: 'network.ports.check', params: { host: 'example.com', ports: '10-1', timeoutMs: 2000 } },
      { method: 'network.ports.check', params: { host: 'example.com', ports: '1-1001', timeoutMs: 2000 } },
      { method: 'network.ports.check', params: { host: 'example.com', ports: '1,'.repeat(4097), timeoutMs: 2000 } },
      { method: 'network.ports.check', params: { host: 'example.com', ports: '80', timeoutMs: 199 } },
      { method: 'network.ports.check', params: { host: 'example.com', ports: '80', timeoutMs: 15001 } },
      { method: 'network.dns.resolve', params: { host: 'example.com', family: 'A' } }
    ];
    for (const [index, params] of invalid.entries()) {
      const result = await invoke(network, `invalid-${index}`, params);
      expect(result.response).toMatchObject({
        id: `invalid-${index}`, error: { data: { code: 'HOST_INVALID_PARAMS' } }
      });
      expect(result.requestNativeService).not.toHaveBeenCalled();
    }
  });

  it('does not expose native network service error details', async () => {
    const port = new FakePort();
    createPluginHostSession({
      app: network,
      port,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      requestNativeService: vi.fn(async () => {
        throw {
          code: 'NETWORK_PING_START_FAILED',
          message: '/Users/alice/private/bin/ping failed\ninternal stack'
        };
      })
    });
    const send = (id: string, method: string, params: unknown): HostRpcMessage => ({
      jsonrpc: '2.0', id, apiVersion: '2.0', appId: network.appId, method, params
    });
    port.receive(send('1', 'host.handshake', {}));
    await flush();
    port.receive(send('2', 'host.network.diagnostics', {
      method: 'network.ping',
      params: { host: 'example.com', count: 4, timeoutSeconds: 2 }
    }));
    await flush();

    expect(port.sent.at(-1)).toMatchObject({
      id: '2',
      error: {
        message: 'Network diagnostics request failed',
        data: { code: 'NETWORK_PING_START_FAILED' }
      }
    });
  });

  it('opens only signed auxiliary windows and delivers activation to the target session', async () => {
    const port = new FakePort();
    const openAuxiliaryWindow = vi.fn(async () => ({ opened: true }));
    const closeAuxiliaryWindow = vi.fn(async () => {});
    const session = createPluginHostSession({
      app: clipboard,
      port,
      windowId: 'history',
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      openAuxiliaryWindow,
      closeAuxiliaryWindow,
      requestNativeService: vi.fn()
    });
    const clipboardRequest = (id: string, method: string, params: unknown = {}): HostRpcMessage => ({
      jsonrpc: '2.0', id, apiVersion: '2.0', appId: clipboard.appId, method, params
    });

    port.receive(clipboardRequest('1', 'host.handshake'));
    await flush();
    port.receive(clipboardRequest('2', 'host.ui.open', {
      windowId: 'preview', payload: { itemId: 'clip-1' }
    }));
    await flush();

    expect(openAuxiliaryWindow).toHaveBeenCalledWith({
      windowId: 'preview', payload: { itemId: 'clip-1' }
    });
    expect(port.sent.at(-1)).toMatchObject({ id: '2', result: { opened: true } });

    port.receive(clipboardRequest('3', 'host.ui.close'));
    await flush();
    expect(closeAuxiliaryWindow).toHaveBeenCalledOnce();
    expect(port.sent.at(-1)).toMatchObject({ id: '3', result: { closed: true } });

    session.notifyActivated({ source: 'shortcut' });
    expect(port.sent.at(-1)).toMatchObject({
      method: 'host.ui.activated',
      params: { windowId: 'history', payload: { source: 'shortcut' } }
    });
  });

  it('authorizes auxiliary controls by presentation and rejects geometry selectors', async () => {
    const actions: unknown[] = [];
    const invokeControl = async (windowId: string | undefined, method: string, params: unknown, permissions = clipboard.permissions) => {
      const port = new FakePort();
      const app = { ...clipboard, permissions, windows: {
        ...clipboard.windows,
        pin: { entry: 'ui/pin.html', presentation: 'floatingPin' },
        overlay: { entry: 'ui/overlay.html', presentation: 'fullscreenOverlay' }
      } } as InstalledPlugin;
      const session = createPluginHostSession({
        app, port, windowId, theme: () => 'dark', notify: vi.fn(), saveFile: vi.fn(),
        resizeAuxiliaryWindow: async (size: unknown) => { actions.push(size); return { resized: true }; },
        startAuxiliaryDrag: async () => { actions.push('drag'); },
        setAuxiliaryInputRegion: async (region: unknown) => { actions.push(region); },
        closeAuxiliaryWindow: async () => { actions.push('close'); }
      } as Parameters<typeof createPluginHostSession>[0]);
      const send = (id: string, method: string, params: unknown): HostRpcMessage => ({
        jsonrpc: '2.0', apiVersion: '2.0', appId: app.appId, id, method, params
      });
      port.receive(send('handshake', 'host.handshake', {})); await flush();
      port.receive(send('control', method, params)); await flush();
      session.terminate();
      port.receive(send('stale', method, params)); await flush();
      expect(port.sent.at(-1)).not.toHaveProperty('id', 'stale');
      return port.sent.at(-1);
    };
    await expect(invokeControl('pin', 'host.ui.resize', { width: 600, height: 400 }))
      .resolves.toMatchObject({ result: { resized: true } });
    await expect(invokeControl('pin', 'host.ui.startDrag', {}))
      .resolves.toMatchObject({ result: { started: true } });
    await expect(invokeControl('overlay', 'host.ui.setInputRegion', { region: { x: 1, y: 2, width: 30, height: 40 } }))
      .resolves.toMatchObject({ result: { updated: true } });
    await expect(invokeControl('overlay', 'host.ui.setInputRegion', { region: null }))
      .resolves.toMatchObject({ result: { updated: true } });
    expect(actions).toEqual([{ width: 600, height: 400 }, 'drag', { x: 1, y: 2, width: 30, height: 40 }, null]);
    for (const [windowId, method, params, permissions] of [
      [undefined, 'host.ui.resize', { width: 1, height: 1 }],
      ['history', 'host.ui.startDrag', {}],
      ['overlay', 'host.ui.resize', { width: 1, height: 1 }],
      ['pin', 'host.ui.setInputRegion', { region: null }],
      ['pin', 'host.ui.resize', { width: 1, height: 1, x: 5 }],
      ['pin', 'host.ui.startDrag', { label: 'main' }],
      ['pin', 'host.ui.close', { handle: 'main' }],
      ['pin', 'host.ui.resize', { width: Infinity, height: 1 }],
      ['pin', 'host.ui.resize', { width: 4097, height: 1 }],
      ['overlay', 'host.ui.setInputRegion', { region: [{ x: 0, y: 0, width: 1, height: 1 }] }],
      ['overlay', 'host.ui.setInputRegion', { region: { x: 0, y: 0, width: -1, height: 1 } }],
      ['pin', 'host.ui.startDrag', {}, []]
    ] as const) {
      const result = await invokeControl(windowId, method, params, permissions ? [...permissions] : undefined);
      expect(result).toHaveProperty('error');
    }
    expect(actions).toHaveLength(4);
  });

  it('retains only single fullscreen overlays when closing an auxiliary window', async () => {
    const actions: unknown[] = [];
    const invokeClose = async (windowId: string, params: unknown) => {
      const port = new FakePort();
      const app = { ...clipboard, windows: {
        ...clipboard.windows,
        pin: { entry: 'ui/pin.html', presentation: 'floatingPin', instancePolicy: 'multiple' },
        overlay: { entry: 'ui/overlay.html', presentation: 'fullscreenOverlay', instancePolicy: 'single' }
      } } as InstalledPlugin;
      const session = createPluginHostSession({
        app, port, windowId, theme: () => 'dark', notify: vi.fn(), saveFile: vi.fn(),
        closeAuxiliaryWindow: async (options?: { retain?: boolean }) => { actions.push(options ?? {}); }
      } as Parameters<typeof createPluginHostSession>[0]);
      port.receive({
        jsonrpc: '2.0', id: 'handshake', apiVersion: '2.0', appId: app.appId,
        method: 'host.handshake', params: {}
      });
      await flush();
      port.receive({
        jsonrpc: '2.0', id: 'close', apiVersion: '2.0', appId: app.appId,
        method: 'host.ui.close', params
      });
      await flush();
      return port.sent.at(-1);
    };

    await expect(invokeClose('overlay', { retain: true })).resolves.toMatchObject({
      id: 'close', result: { closed: false, retained: true }
    });
    expect(actions).toEqual([{ retain: true }]);
    await expect(invokeClose('pin', { retain: true })).resolves.toMatchObject({
      id: 'close', error: { data: { code: 'HOST_INVALID_PARAMS' } }
    });
    expect(actions).toEqual([{ retain: true }]);
    await expect(invokeClose('pin', {})).resolves.toMatchObject({
      id: 'close', result: { closed: true }
    });
    expect(actions).toEqual([{ retain: true }, {}]);
  });

  it('preserves bounded main-origin activation payloads exactly', async () => {
    const delivered: unknown[] = [];
    const port = new FakePort();
    createPluginHostSession({ app: clipboard, port, theme: () => 'dark', notify: vi.fn(), saveFile: vi.fn(),
      openAuxiliaryWindow: async (input) => { delivered.push(input.payload); return { opened: true }; } });
    const send = (id: string, method: string, params: unknown): HostRpcMessage => ({
      jsonrpc: '2.0', apiVersion: '2.0', appId: clipboard.appId, id, method, params
    });
    port.receive(send('handshake', 'host.handshake', {})); await flush();
    for (const payload of [{ source: 'main' }, { source: 'main', recordingOptions: { resolution: '1080', frameRate: 30 } }]) {
      port.receive(send('open', 'host.ui.open', { windowId: 'history', payload })); await flush();
    }
    expect(delivered).toEqual([{ source: 'main' }, { source: 'main', recordingOptions: { resolution: '1080', frameRate: 30 } }]);
    port.receive(send('geometry', 'host.ui.open', { windowId: 'history', width: 500, payload: {} })); await flush();
    expect(port.sent.at(-1)).toHaveProperty('error');
    expect(delivered).toHaveLength(2);
  });

  it('rejects unauthorized, unknown, and oversized auxiliary window requests', async () => {
    const openAuxiliaryWindow = vi.fn();
    const invoke = async (app: InstalledPlugin, id: string, params: unknown) => {
      const port = new FakePort();
      createPluginHostSession({
        app,
        port,
        theme: () => 'dark',
        notify: vi.fn(),
        saveFile: vi.fn(),
        openAuxiliaryWindow,
        requestNativeService: vi.fn()
      });
      const send = (requestId: string, method: string, requestParams: unknown): HostRpcMessage => ({
        jsonrpc: '2.0', id: requestId, apiVersion: '2.0', appId: app.appId,
        method, params: requestParams
      });
      port.receive(send('handshake', 'host.handshake', {}));
      await flush();
      port.receive(send(id, 'host.ui.open', params));
      await flush();
      return port.sent.at(-1);
    };

    await expect(invoke(
      { ...clipboard, permissions: ['host.clipboard.history'] },
      'permission',
      { windowId: 'history' }
    )).resolves.toMatchObject({ error: { data: { code: 'HOST_PERMISSION_DENIED' } } });
    await expect(invoke(clipboard, 'unknown', { windowId: 'settings' }))
      .resolves.toMatchObject({ error: { data: { code: 'HOST_UI_WINDOW_NOT_DECLARED' } } });
    await expect(invoke(clipboard, 'large', {
      windowId: 'history', payload: { value: 'x'.repeat(65 * 1024) }
    })).resolves.toMatchObject({ error: { data: { code: 'HOST_UI_PAYLOAD_TOO_LARGE' } } });
    expect(openAuxiliaryWindow).not.toHaveBeenCalled();
  });

  it('routes only the eight clipboard service methods', async () => {
    const port = new FakePort();
    const requestNativeService = vi.fn(async (method: string) => (
      method === 'clipboard.history.list' ? [] : { ok: true }
    ));
    createPluginHostSession({
      app: clipboard,
      port,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      requestNativeService
    });
    const send = (id: string, method: string, params: unknown = {}): HostRpcMessage => ({
      jsonrpc: '2.0', id, apiVersion: '2.0', appId: clipboard.appId, method, params
    });
    port.receive(send('1', 'host.handshake'));
    await flush();

    const allowed = [
      'clipboard.history.list', 'clipboard.history.get', 'clipboard.history.pin',
      'clipboard.history.delete', 'clipboard.history.clearUnpinned',
      'clipboard.history.restore', 'clipboard.settings.get', 'clipboard.settings.update'
    ];
    for (const [index, method] of allowed.entries()) {
      port.receive(send(String(index + 2), 'host.clipboard.history', { method, params: {} }));
      await flush();
    }
    expect(requestNativeService).toHaveBeenCalledTimes(8);

    port.receive(send('denied', 'host.clipboard.history', {
      method: 'clipboard.history.exportDatabase', params: {}
    }));
    await flush();
    expect(port.sent.at(-1)).toMatchObject({
      id: 'denied', error: { data: { code: 'HOST_CLIPBOARD_METHOD_DENIED' } }
    });
    expect(requestNativeService).toHaveBeenCalledTimes(8);
  });

  it('enforces the public clipboard DTO and list page boundary', async () => {
    const port = new FakePort();
    const requestNativeService = vi.fn(async (method: string): Promise<unknown> => {
      if (method === 'clipboard.history.list') {
        return Array.from({ length: 101 }, (_, index) => ({ id: `clip-${index}` }));
      }
      return {
        id: 'clip-image',
        kind: 'image',
        assetPath: '/home/user/.local/share/attool/clipboard/private.png'
      };
    });
    createPluginHostSession({
      app: clipboard,
      port,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      requestNativeService
    });
    const send = (id: string, method: string, params: unknown = {}): HostRpcMessage => ({
      jsonrpc: '2.0', id, apiVersion: '2.0', appId: clipboard.appId, method, params
    });
    port.receive(send('handshake', 'host.handshake'));
    await flush();

    port.receive(send('request-limit', 'host.clipboard.history', {
      method: 'clipboard.history.list', params: { limit: 101 }
    }));
    await flush();
    expect(port.sent.at(-1)).toMatchObject({
      id: 'request-limit', error: { data: { code: 'HOST_INVALID_PARAMS' } }
    });
    expect(requestNativeService).not.toHaveBeenCalled();

    port.receive(send('response-limit', 'host.clipboard.history', {
      method: 'clipboard.history.list', params: { limit: 100 }
    }));
    await flush();
    expect(port.sent.at(-1)).toMatchObject({
      id: 'response-limit', error: { data: { code: 'HOST_CLIPBOARD_RESPONSE_INVALID' } }
    });

    port.receive(send('path', 'host.clipboard.history', {
      method: 'clipboard.history.get', params: { id: 'clip-image' }
    }));
    await flush();
    expect(port.sent.at(-1)).toMatchObject({
      id: 'path', error: { data: { code: 'HOST_CLIPBOARD_RESPONSE_INVALID' } }
    });
    expect(JSON.stringify(port.sent.at(-1))).not.toContain('/home/user');

    requestNativeService.mockResolvedValueOnce({
      id: 'clip-image',
      kind: 'image',
      previewDataUrl: `data:image/png;base64,${'a'.repeat(2 * 1024 * 1024)}`
    });
    port.receive(send('preview-limit', 'host.clipboard.history', {
      method: 'clipboard.history.get', params: { id: 'clip-image' }
    }));
    await flush();
    expect(port.sent.at(-1)).toMatchObject({
      id: 'preview-limit', error: { data: { code: 'HOST_CLIPBOARD_RESPONSE_INVALID' } }
    });
  });

  it('accepts clipboard items without an image preview', async () => {
    const port = new FakePort();
    const result = {
      items: [{
        id: 'clip-text',
        kind: 'text',
        preview: 'plain text',
        previewDataUrl: null
      }],
      nextCursor: null
    };
    createPluginHostSession({
      app: clipboard,
      port,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      requestNativeService: vi.fn(async () => result)
    });
    const send = (id: string, method: string, params: unknown = {}): HostRpcMessage => ({
      jsonrpc: '2.0', id, apiVersion: '2.0', appId: clipboard.appId, method, params
    });
    port.receive(send('handshake', 'host.handshake'));
    await flush();

    port.receive(send('list', 'host.clipboard.history', {
      method: 'clipboard.history.list', params: { limit: 50 }
    }));
    await flush();

    expect(port.sent.at(-1)).toMatchObject({ id: 'list', result });
  });

  it('exposes PSD selections as one-use template tokens', async () => {
    const port = new FakePort();
    const requestService = vi.fn(async () => ({ id: 'template-1' }));
    const pickTemplateFiles = vi.fn(async () => [
      { path: '/home/user/private/source.psd', name: 'source.psd' }
    ]);
    createPluginHostSession({
      app: template,
      port,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      pickTemplateFiles,
      requestNativeService: requestService
    });
    const templateRequest = (id: string, method: string, params: unknown = {}): HostRpcMessage => ({
      jsonrpc: '2.0', id, apiVersion: '2.0', appId: template.appId, method, params
    });

    port.receive(templateRequest('1', 'host.handshake'));
    await flush();
    port.receive(templateRequest('2', 'host.template.pickFiles', {
      kind: 'psd', multiple: false
    }));
    await flush();

    expect(pickTemplateFiles).toHaveBeenCalledWith({ kind: 'psd', multiple: false });
    const selection = (port.sent[1] as {
      result: { cancelled: false; files: Array<{ token: string; name: string }> }
    }).result.files[0]!;
    expect(selection.name).toBe('source.psd');
    expect(selection.token).not.toContain('/home/user');
    expect(JSON.stringify(port.sent[1])).not.toContain('/home/user');

    port.receive(templateRequest('3', 'host.template.project', {
      method: 'template.psd.import', params: { fileToken: selection.token }
    }));
    await flush();
    expect(requestService).toHaveBeenCalledWith('template.psd.import', {
      sourcePath: '/home/user/private/source.psd'
    });

    port.receive(templateRequest('4', 'host.template.project', {
      method: 'template.psd.import', params: { fileToken: selection.token }
    }));
    await flush();
    expect(port.sent.at(-1)).toMatchObject({
      id: '4', error: { data: { code: 'HOST_TEMPLATE_TOKEN_CONSUMED' } }
    });
    expect(requestService).toHaveBeenCalledTimes(1);
  });

  it('resolves image and directory tokens only for their declared template fields', async () => {
    const port = new FakePort();
    const requestService = vi.fn(async () => ({ ok: true }));
    createPluginHostSession({
      app: template,
      port,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      pickTemplateFiles: vi.fn(async () => [
        { path: '/home/user/a.png', name: 'a.png' },
        { path: '/home/user/b.jpg', name: 'b.jpg' }
      ]),
      pickTemplateDirectory: vi.fn(async () => ({
        path: '/home/user/Exports', name: 'Exports'
      })),
      requestNativeService: requestService
    });
    const templateRequest = (id: string, method: string, params: unknown = {}): HostRpcMessage => ({
      jsonrpc: '2.0', id, apiVersion: '2.0', appId: template.appId, method, params
    });

    port.receive(templateRequest('1', 'host.handshake'));
    await flush();
    port.receive(templateRequest('2', 'host.template.pickFiles', {
      kind: 'image', multiple: true
    }));
    await flush();
    const files = (port.sent[1] as {
      result: { files: Array<{ token: string; name: string }> }
    }).result.files;

    port.receive(templateRequest('3', 'host.template.project', {
      method: 'template.psd.import', params: { fileToken: files[0]!.token }
    }));
    await flush();
    expect(port.sent.at(-1)).toMatchObject({
      id: '3', error: { data: { code: 'HOST_TEMPLATE_TOKEN_TYPE_MISMATCH' } }
    });

    port.receive(templateRequest('4', 'host.template.project', {
      method: 'template.batch.sources.register',
      params: { fileTokens: files.map((file) => file.token) }
    }));
    await flush();
    expect(requestService).toHaveBeenLastCalledWith('template.batch.sources.register', {
      sourcePaths: ['/home/user/a.png', '/home/user/b.jpg']
    });

    port.receive(templateRequest('5', 'host.template.pickDirectory'));
    await flush();
    const directory = (port.sent.at(-1) as {
      result: { token: string; name: string }
    }).result;
    expect(directory).toMatchObject({ name: 'Exports' });
    expect(JSON.stringify(directory)).not.toContain('/home/user');

    port.receive(templateRequest('6', 'host.template.project', {
      method: 'template.batch.save',
      params: { outputIds: ['output-1'], directoryToken: directory.token }
    }));
    await flush();
    expect(requestService).toHaveBeenLastCalledWith('template.batch.save', {
      outputIds: ['output-1'], targetDirectory: '/home/user/Exports'
    });
  });

  it.each([
    { result: { outputs: [{ id: 'output-1', filePath: '/tmp/private/output.png' }] } },
    { result: { outputs: [{ id: 'output-1', url: '/tmp/private/output.png' }] } },
    { result: { outputs: [{ id: 'output-1', url: 'C:\\Users\\private\\output.png' }] } },
    { result: { outputs: [{ id: 'output-1', url: '\\\\server\\private\\output.png' }] } },
    { result: { outputs: [{ id: 'output-1', url: 'file:///tmp/private/output.png' }] } }
  ])('rejects local paths returned by template batch methods: $result', async ({ result }) => {
    const port = new FakePort();
    createPluginHostSession({
      app: template,
      port,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      requestNativeService: vi.fn(async () => result)
    });
    const templateRequest = (id: string, method: string, params: unknown = {}): HostRpcMessage => ({
      jsonrpc: '2.0', id, apiVersion: '2.0', appId: template.appId, method, params
    });

    port.receive(templateRequest('1', 'host.handshake'));
    await flush();
    port.receive(templateRequest('2', 'host.template.project', {
      method: 'template.batch.run', params: { templateId: 'template-1', tasks: [] }
    }));
    await flush();

    expect(port.sent.at(-1)).toMatchObject({
      id: '2', error: { data: { code: 'HOST_TEMPLATE_PATH_EXPOSED' } }
    });
    expect(JSON.stringify(port.sent.at(-1))).not.toContain('private');
  });

  it('does not expose Native Service error paths to template plugins', async () => {
    const port = new FakePort();
    createPluginHostSession({
      app: template,
      port,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      requestNativeService: vi.fn(async () => {
        throw {
          code: 'TEMPLATE_PSD_PARSE_FAILED',
          message: 'Cannot parse /home/user/private/source.psd'
        };
      })
    });
    const templateRequest = (id: string, method: string, params: unknown = {}): HostRpcMessage => ({
      jsonrpc: '2.0', id, apiVersion: '2.0', appId: template.appId, method, params
    });

    port.receive(templateRequest('1', 'host.handshake'));
    await flush();
    port.receive(templateRequest('2', 'host.template.project', {
      method: 'template.templates.list', params: {}
    }));
    await flush();

    expect(port.sent.at(-1)).toMatchObject({
      id: '2',
      error: {
        message: 'Template service request failed',
        data: { code: 'TEMPLATE_PSD_PARSE_FAILED' }
      }
    });
    expect(JSON.stringify(port.sent.at(-1))).not.toContain('/home/user/private');
  });

  it('does not expose paths disguised as template service error codes', async () => {
    const port = new FakePort();
    createPluginHostSession({
      app: template,
      port,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      requestNativeService: vi.fn(async () => {
        throw { code: '/home/user/private.psd', message: 'Import failed' };
      })
    });
    const templateRequest = (id: string, method: string, params: unknown = {}): HostRpcMessage => ({
      jsonrpc: '2.0', id, apiVersion: '2.0', appId: template.appId, method, params
    });

    port.receive(templateRequest('1', 'host.handshake'));
    await flush();
    port.receive(templateRequest('2', 'host.template.project', {
      method: 'template.templates.list', params: {}
    }));
    await flush();

    expect(port.sent.at(-1)).toMatchObject({
      id: '2', error: { data: { code: 'NATIVE_SERVICE_REQUEST_FAILED' } }
    });
    expect(JSON.stringify(port.sent.at(-1))).not.toContain('/home/user');
  });

  it('forwards only declared service-owned template settings methods', async () => {
    const port = new FakePort();
    const requestService = vi.fn(async (method: string) =>
      method === 'template.settings.get' ? { value: '1' } : { updated: true }
    );
    createPluginHostSession({
      app: template,
      port,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      requestNativeService: requestService
    });
    const send = (id: string, method: string, params: unknown = {}): HostRpcMessage => ({
      jsonrpc: '2.0', id, apiVersion: '2.0', appId: template.appId, method, params
    });

    port.receive(send('1', 'host.handshake'));
    await flush();
    port.receive(send('2', 'host.template.project', {
      method: 'template.settings.get', params: { key: 'propsCollapsed' }
    }));
    await flush();
    port.receive(send('3', 'host.template.project', {
      method: 'template.settings.update', params: { key: 'propsCollapsed', value: '0' }
    }));
    await flush();

    expect(requestService).toHaveBeenNthCalledWith(1, 'template.settings.get', {
      key: 'propsCollapsed'
    });
    expect(requestService).toHaveBeenNthCalledWith(2, 'template.settings.update', {
      key: 'propsCollapsed', value: '0'
    });

    port.receive(send('4', 'host.template.project', {
      method: 'template.settings.reset', params: {}
    }));
    await flush();
    expect(port.sent.at(-1)).toMatchObject({
      id: '4', error: { data: { code: 'HOST_TEMPLATE_METHOD_DENIED' } }
    });
    expect(requestService).toHaveBeenCalledTimes(2);
  });

  it('rejects template picker results outside the declared file kind', async () => {
    const port = new FakePort();
    createPluginHostSession({
      app: template,
      port,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      pickTemplateFiles: vi.fn(async () => [
        { path: '/home/user/private.txt', name: 'private.txt' }
      ]),
      requestNativeService: vi.fn()
    });
    const templateRequest = (id: string, method: string, params: unknown = {}): HostRpcMessage => ({
      jsonrpc: '2.0', id, apiVersion: '2.0', appId: template.appId, method, params
    });

    port.receive(templateRequest('1', 'host.handshake'));
    await flush();
    port.receive(templateRequest('2', 'host.template.pickFiles', {
      kind: 'image', multiple: false
    }));
    await flush();

    expect(port.sent.at(-1)).toMatchObject({
      id: '2', error: { data: { code: 'HOST_TEMPLATE_FILE_TYPE_INVALID' } }
    });
    expect(JSON.stringify(port.sent.at(-1))).not.toContain('/home/user');
  });

  it('cancels template selections and rejects unscoped or unauthorized requests', async () => {
    const port = new FakePort();
    const requestService = vi.fn();
    createPluginHostSession({
      app: template,
      port,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      pickTemplateFiles: vi.fn(async () => null),
      pickTemplateDirectory: vi.fn(async () => null),
      requestNativeService: requestService
    });
    const templateRequest = (id: string, method: string, params: unknown = {}): HostRpcMessage => ({
      jsonrpc: '2.0', id, apiVersion: '2.0', appId: template.appId, method, params
    });

    port.receive(templateRequest('1', 'host.handshake'));
    await flush();
    port.receive(templateRequest('2', 'host.template.pickFiles', {
      kind: 'image', multiple: true
    }));
    await flush();
    expect(port.sent.at(-1)).toMatchObject({
      id: '2', result: { cancelled: true, files: [] }
    });
    port.receive(templateRequest('3', 'host.template.pickDirectory'));
    await flush();
    expect(port.sent.at(-1)).toMatchObject({ id: '3', result: { cancelled: true } });

    port.receive(templateRequest('4', 'host.template.project', {
      method: 'template.assets.import', params: { fileToken: '/etc/passwd' }
    }));
    await flush();
    expect(port.sent.at(-1)).toMatchObject({
      id: '4', error: { data: { code: 'HOST_TEMPLATE_TOKEN_REQUIRED' } }
    });
    port.receive(templateRequest('5', 'host.template.project', {
      method: 'template.process.spawn', params: {}
    }));
    await flush();
    expect(port.sent.at(-1)).toMatchObject({
      id: '5', error: { data: { code: 'HOST_TEMPLATE_METHOD_DENIED' } }
    });
    expect(requestService).not.toHaveBeenCalled();

    const deniedPort = new FakePort();
    createPluginHostSession({
      app: { ...template, permissions: [] },
      port: deniedPort,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      pickTemplateFiles: vi.fn(async () => null),
      requestNativeService: requestService
    });
    deniedPort.receive({
      jsonrpc: '2.0', id: '1', apiVersion: '2.0', appId: template.appId,
      method: 'host.handshake', params: {}
    });
    await flush();
    deniedPort.receive({
      jsonrpc: '2.0', id: '2', apiVersion: '2.0', appId: template.appId,
      method: 'host.template.pickFiles', params: { kind: 'psd', multiple: false }
    });
    await flush();
    expect(deniedPort.sent.at(-1)).toMatchObject({
      id: '2', error: { data: { code: 'HOST_PERMISSION_DENIED' } }
    });
  });

  it('routes only declared download task methods and pushes task events', async () => {
    const port = new FakePort();
    const requestService = vi.fn(async (_method: string, _params: unknown) => ({ id: 'dl-1' }));
    const pickDirectory = vi.fn(async () => '/home/user/Downloads');
    const session = createPluginHostSession({
      app: aria2,
      port,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      pickDirectory,
      requestNativeService: requestService
    });
    const downloadRequest = (id: string, method: string, params: unknown = {}): HostRpcMessage => ({
      jsonrpc: '2.0', id, apiVersion: '2.0', appId: aria2.appId, method, params
    });

    port.receive(downloadRequest('1', 'host.handshake'));
    await flush();
    port.receive(downloadRequest('2', 'host.download.pickDirectory', {
      defaultPath: '/home/user'
    }));
    await flush();
    expect(pickDirectory).toHaveBeenCalledWith('/home/user');
    expect(port.sent[1]).toMatchObject({
      id: '2', result: { cancelled: false, path: '/home/user/Downloads' }
    });

    port.receive(downloadRequest('3', 'host.download.tasks', {
      method: 'download.tasks.start',
      params: { request: { url: 'https://example.com/file.zip' } }
    }));
    await flush();
    expect(requestService).toHaveBeenCalledWith('download.tasks.start', {
      request: { url: 'https://example.com/file.zip' }
    });

    port.receive(downloadRequest('4', 'host.download.tasks', {
      method: 'download.process.spawn', params: {}
    }));
    await flush();
    expect(port.sent.at(-1)).toMatchObject({
      id: '4', error: { data: { code: 'HOST_DOWNLOAD_METHOD_DENIED' } }
    });
    expect(requestService).toHaveBeenCalledTimes(1);

    session.notifyNativeServiceEvent({ id: 'dl-1', status: 'running', progress: 25 });
    expect(port.sent.at(-1)).toMatchObject({
      apiVersion: '2.0',
      method: 'host.download.taskEvent',
      params: { id: 'dl-1', status: 'running', progress: 25 }
    });
    session.terminate();
  });

  it.each([
    ['download.settings.get', {}],
    ['download.settings.update', { settings: { githubAcceleratorUrl: 'https://gh-proxy.com' } }]
  ])('forwards %s through the download tasks permission', async (method, params) => {
    const port = new FakePort();
    const settings = { githubAcceleratorUrl: 'https://gh-proxy.com' };
    const requestService = vi.fn(async (_method: string, _params: unknown) => settings);
    createPluginHostSession({
      app: aria2,
      port,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      requestNativeService: requestService
    });
    port.receive({
      jsonrpc: '2.0', id: 'handshake', apiVersion: '2.0', appId: aria2.appId,
      method: 'host.handshake', params: {}
    });
    await flush();
    port.receive({
      jsonrpc: '2.0', id: 'settings', apiVersion: '2.0', appId: aria2.appId,
      method: 'host.download.tasks', params: { method, params }
    });
    await flush();

    expect(port.sent.at(-1)).toEqual({
      jsonrpc: '2.0', id: 'settings', apiVersion: '2.0', appId: aria2.appId,
      result: settings
    });
    expect(requestService.mock.calls).toEqual([[method, params]]);
  });

  it.each(['download.settings.get', 'download.settings.update'])(
    'denies %s without the download tasks permission', async (method) => {
      const port = new FakePort();
      const requestService = vi.fn();
      createPluginHostSession({
        app: { ...aria2, permissions: [] },
        port,
        theme: () => 'dark',
        notify: vi.fn(),
        saveFile: vi.fn(),
        requestNativeService: requestService
      });
      port.receive({
        jsonrpc: '2.0', id: 'handshake', apiVersion: '2.0', appId: aria2.appId,
        method: 'host.handshake', params: {}
      });
      await flush();
      port.receive({
        jsonrpc: '2.0', id: 'settings', apiVersion: '2.0', appId: aria2.appId,
        method: 'host.download.tasks', params: { method, params: {} }
      });
      await flush();

      expect(port.sent.at(-1)).toMatchObject({
        id: 'settings', error: { data: { code: 'HOST_PERMISSION_DENIED' } }
      });
      expect(requestService).not.toHaveBeenCalled();
    }
  );

  it.each(['download.settings.reset', 'download.settings.unknown', 'download.unknown'])(
    'denies undeclared download method %s before service dispatch', async (method) => {
      const port = new FakePort();
      const requestService = vi.fn();
      createPluginHostSession({
        app: aria2,
        port,
        theme: () => 'dark',
        notify: vi.fn(),
        saveFile: vi.fn(),
        requestNativeService: requestService
      });
      port.receive({
        jsonrpc: '2.0', id: 'handshake', apiVersion: '2.0', appId: aria2.appId,
        method: 'host.handshake', params: {}
      });
      await flush();
      port.receive({
        jsonrpc: '2.0', id: 'settings', apiVersion: '2.0', appId: aria2.appId,
        method: 'host.download.tasks', params: { method, params: {} }
      });
      await flush();

      expect(port.sent.at(-1)).toMatchObject({
        id: 'settings', error: { data: { code: 'HOST_DOWNLOAD_METHOD_DENIED' } }
      });
      expect(requestService).not.toHaveBeenCalled();
    }
  );

  it('routes native service events by payload when a plugin declares multiple domains', async () => {
    const port = new FakePort();
    const session = createPluginHostSession({
      app: {
        ...aria2,
        permissions: ['host.http.stream', 'host.download.tasks']
      },
      port,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      requestNativeService: vi.fn()
    });
    const hybridRequest = (id: string, method: string): HostRpcMessage => ({
      jsonrpc: '2.0', id, apiVersion: '2.0', appId: aria2.appId, method, params: {}
    });

    port.receive(hybridRequest('1', 'host.handshake'));
    await flush();
    session.notifyNativeServiceEvent({
      sessionId: 'sse-1', generation: 1, message: { kind: 'open' }
    });
    expect(port.sent.at(-1)).toMatchObject({ method: 'host.http.streamEvent' });

    session.notifyNativeServiceEvent({ id: 'dl-1', status: 'running', progress: 25 });
    expect(port.sent.at(-1)).toMatchObject({ method: 'host.download.taskEvent' });

    const sentCount = port.sent.length;
    session.notifyNativeServiceEvent({});
    expect(port.sent).toHaveLength(sentCount);
    session.terminate();
  });

  it('routes exactly the nineteen AI methods through the AI capability', async () => {
    const port = new FakePort();
    const requestNativeService = vi.fn(async (method: string) => ({ method }));
    createPluginHostSession({
      app: ai,
      port,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      pickAiAttachment: vi.fn(async () => ({
        path: '/tmp/test.png', name: 'test.png', mime: 'image/png' as const
      })),
      requestNativeService
    });
    const send = (id: string, method: string, params: unknown = {}): HostRpcMessage => ({
      jsonrpc: '2.0', id, apiVersion: '2.0', appId: ai.appId, method, params
    });
    const methods = [
      'ai.providers.list',
      'ai.providers.upsert',
      'ai.providers.delete',
      'ai.providers.models.fetch',
      'ai.models.list',
      'ai.models.upsert',
      'ai.models.delete',
      'ai.sessions.list',
      'ai.sessions.create',
      'ai.sessions.get',
      'ai.sessions.update',
      'ai.sessions.delete',
      'ai.messages.send',
      'ai.messages.cancel',
      'ai.messages.retry',
      'ai.sessions.export',
      'ai.config.export',
      'ai.config.import',
      'ai.attachments.import'
    ];

    port.receive(send('1', 'host.handshake'));
    await flush();
    port.receive(send('attachment', 'host.ai.pickAttachment'));
    await flush();
    const picked = (port.sent.at(-1) as {
      result: { token: string; name: string; mime: string }
    }).result;
    methods.forEach((method, index) => {
      const params = method === 'ai.attachments.import'
        ? { token: picked.token, name: picked.name, mime: picked.mime }
        : {};
      port.receive(send(String(index + 2), 'host.ai.chat', { method, params }));
    });
    await flush();

    expect(requestNativeService.mock.calls.map(([method]) => method)).toEqual(methods);
    port.receive(send('21', 'host.ai.chat', { method: 'ai.process.spawn', params: {} }));
    await flush();
    expect(port.sent.at(-1)).toMatchObject({
      id: '21', error: { data: { code: 'HOST_AI_METHOD_DENIED' } }
    });
    expect(requestNativeService).toHaveBeenCalledTimes(19);
  });

  it('bounds AI transport parameters and rejects unknown envelope fields', async () => {
    const port = new FakePort();
    const requestNativeService = vi.fn();
    createPluginHostSession({
      app: ai,
      port,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      requestNativeService
    });
    const send = (id: string, params: unknown): HostRpcMessage => ({
      jsonrpc: '2.0', id, apiVersion: '2.0', appId: ai.appId,
      method: 'host.ai.chat', params
    });
    port.receive({ ...send('1', {}), method: 'host.handshake' });
    await flush();

    port.receive(send('2', {
      method: 'ai.config.import', params: { json: 'x'.repeat(2 * 1024 * 1024 + 1) }
    }));
    port.receive(send('3', {
      method: 'ai.providers.list', params: {}, extra: true
    }));
    await flush();

    expect(port.sent.slice(-2)).toEqual([
      expect.objectContaining({ id: '2', error: { code: -32602, message: expect.any(String), data: { code: 'HOST_INVALID_PARAMS' } } }),
      expect.objectContaining({ id: '3', error: { code: -32602, message: expect.any(String), data: { code: 'HOST_INVALID_PARAMS' } } })
    ]);
    expect(requestNativeService).not.toHaveBeenCalled();
  });

  it('exposes AI attachments as opaque single-use tokens', async () => {
    const port = new FakePort();
    const requestNativeService = vi.fn(async () => ({ id: 'attachment-1' }));
    createPluginHostSession({
      app: ai,
      port,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      pickAiAttachment: vi.fn(async () => ({
        path: '/Users/private/diagram.png', name: 'diagram.png', mime: 'image/png' as const
      })),
      requestNativeService
    });
    const send = (id: string, method: string, params: unknown = {}): HostRpcMessage => ({
      jsonrpc: '2.0', id, apiVersion: '2.0', appId: ai.appId, method, params
    });
    port.receive(send('1', 'host.handshake'));
    await flush();
    port.receive(send('2', 'host.ai.pickAttachment'));
    await flush();
    const selection = (port.sent.at(-1) as { result: {
      token: string; name: string; mime: string
    } }).result;
    expect(selection).toMatchObject({ name: 'diagram.png', mime: 'image/png' });
    expect(selection.token).not.toContain('/Users/private');

    const importParams = { token: selection.token, name: selection.name, mime: selection.mime };
    port.receive(send('3', 'host.ai.chat', {
      method: 'ai.attachments.import', params: importParams
    }));
    await flush();
    expect(requestNativeService).toHaveBeenCalledWith('ai.attachments.import', {
      sourcePath: '/Users/private/diagram.png', name: 'diagram.png', mime: 'image/png'
    });

    port.receive(send('4', 'host.ai.chat', {
      method: 'ai.attachments.import', params: importParams
    }));
    port.receive(send('5', 'host.ai.chat', {
      method: 'ai.attachments.import',
      params: { sourcePath: '/Users/private/diagram.png', name: 'diagram.png', mime: 'image/png' }
    }));
    await flush();
    expect(port.sent.slice(-2)).toEqual([
      expect.objectContaining({ id: '4', error: expect.objectContaining({ data: { code: 'HOST_AI_ATTACHMENT_TOKEN_USED' } }) }),
      expect.objectContaining({ id: '5', error: expect.objectContaining({ data: { code: 'HOST_INVALID_PARAMS' } }) })
    ]);
    expect(requestNativeService).toHaveBeenCalledTimes(1);
  });

  it('validates bounded AI message events and removes service error details', async () => {
    const port = new FakePort();
    const requestNativeService = vi.fn(async () => {
      throw { code: 'AI_PROVIDER_HTTP', message: 'sk-secret /Users/private/database.sqlite3' };
    });
    const session = createPluginHostSession({
      app: ai,
      port,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      requestNativeService
    });
    const send = (id: string, method: string, params: unknown = {}): HostRpcMessage => ({
      jsonrpc: '2.0', id, apiVersion: '2.0', appId: ai.appId, method, params
    });
    port.receive(send('1', 'host.handshake'));
    await flush();
    session.notifyNativeServiceEvent({
      type: 'ai.message.delta', sessionId: 'session-1', messageId: 'message-1',
      sequence: 1, text: 'Hello'
    });
    expect(port.sent.at(-1)).toMatchObject({
      method: 'host.ai.messageEvent',
      params: { type: 'ai.message.delta', sequence: 1, text: 'Hello' }
    });
    const validCount = port.sent.length;
    for (const event of [
      { type: 'ai.message.delta', sessionId: 'session-1', messageId: 'message-1', sequence: 0, text: 'x' },
      { type: 'ai.message.delta', sessionId: 'session-1', messageId: 'message-1', sequence: 2, text: 'x'.repeat(64 * 1024 + 1) },
      { type: 'ai.message.delta', sessionId: 'session-1', messageId: 'message-1', sequence: 2, text: 'x', path: '/private' }
    ]) session.notifyNativeServiceEvent(event);
    expect(port.sent).toHaveLength(validCount);

    session.notifyNativeServiceEvent({
      type: 'ai.message.finished', sessionId: 'session-1', messageId: 'message-1',
      sequence: 2, status: 'done', promptTokens: 3, completionTokens: 5, error: null
    });
    expect(port.sent.at(-1)).toMatchObject({ method: 'host.ai.messageEvent' });
    session.notifyNativeServiceEvent({
      type: 'ai.message.finished', sessionId: 'session-1', messageId: 'message-1',
      sequence: 3, status: 'cancelled', promptTokens: 0, completionTokens: 0, error: null
    });
    expect(port.sent.at(-1)).toMatchObject({
      method: 'host.ai.messageEvent', params: { status: 'cancelled', error: null }
    });
    const terminalCount = port.sent.length;
    for (const event of [
      {
        type: 'ai.message.finished', sessionId: 'session-1', messageId: 'message-1',
        sequence: 3, status: 'error', promptTokens: 0, completionTokens: 0,
        error: 'sk-secret /Users/private/database.sqlite3'
      },
      {
        type: 'ai.message.finished', sessionId: 'session-1', messageId: 'message-1',
        sequence: 3, status: 'error', promptTokens: 0, completionTokens: 0,
        error: '错'.repeat(1025)
      },
      {
        type: 'ai.message.finished', sessionId: 'session-1', messageId: 'message-1',
        sequence: 3, status: 'unknown', promptTokens: -1, completionTokens: 0,
        error: 'AI_PROVIDER_HTTP'
      },
      {
        type: 'ai.message.finished', sessionId: 'session-1', messageId: 'message-1',
        sequence: 3, status: 'done', promptTokens: 0, completionTokens: 0,
        error: 'AI_PROVIDER_HTTP'
      },
      {
        type: 'ai.message.finished', sessionId: 'session-1', messageId: 'message-1',
        sequence: 3, status: 'cancelled', promptTokens: 0, completionTokens: 0,
        error: 'AI_CANCELLED'
      },
      {
        type: 'ai.message.finished', sessionId: 'session-1', messageId: 'message-1',
        sequence: 3, status: 'error', promptTokens: 0, completionTokens: 0,
        error: null
      },
      {
        type: 'ai.message.finished', sessionId: 'session-1', messageId: 'message-1',
        sequence: 3, status: ['done'], promptTokens: 0, completionTokens: 0,
        error: null
      }
    ]) session.notifyNativeServiceEvent(event);
    expect(port.sent).toHaveLength(terminalCount);

    session.notifyNativeServiceEvent({
      type: 'ai.message.finished', sessionId: 'session-1', messageId: 'message-1',
      sequence: 3, status: 'error', promptTokens: 0, completionTokens: 0,
      error: 'AI_PROVIDER_HTTP'
    });
    expect(port.sent.at(-1)).toMatchObject({
      method: 'host.ai.messageEvent', params: { error: 'AI_PROVIDER_HTTP' }
    });

    port.receive(send('2', 'host.ai.chat', { method: 'ai.providers.list', params: {} }));
    await flush();
    expect(port.sent.at(-1)).toMatchObject({
      id: '2',
      error: { message: 'AI service request failed', data: { code: 'AI_PROVIDER_HTTP' } }
    });
    expect(JSON.stringify(port.sent.at(-1))).not.toMatch(/secret|Users|sqlite/i);
  });

  it('routes content-free clipboard history changes only to the clipboard capability', async () => {
    const port = new FakePort();
    const session = createPluginHostSession({
      app: clipboard,
      port,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      requestNativeService: vi.fn()
    });
    const send = (id: string, method: string): HostRpcMessage => ({
      jsonrpc: '2.0', id, apiVersion: '2.0', appId: clipboard.appId, method, params: {}
    });
    port.receive(send('1', 'host.handshake'));
    await flush();

    session.notifyNativeServiceEvent({
      type: 'clipboard.history.changed',
      revision: 7,
      contentText: 'must not cross the host boundary',
      assetPath: '/private/clipboard.png'
    });

    expect(port.sent.at(-1)).toMatchObject({
      method: 'host.clipboard.historyChanged',
      params: { type: 'clipboard.history.changed', revision: 7 }
    });
    expect(JSON.stringify(port.sent.at(-1))).not.toMatch(/content|path/i);
    session.terminate();
  });

  it('routes HTTP Host API 2.0 methods by declared capability and pushes service events', async () => {
    const port = new FakePort();
    const requestService = vi.fn(async (_method: string, _params: unknown) => ({ ok: true }));
    const session = createPluginHostSession({
      app: http,
      port,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      requestNativeService: requestService
    });
    const httpRequest = (id: string, method: string, params: unknown = {}): HostRpcMessage => ({
      jsonrpc: '2.0',
      id,
      apiVersion: '2.0',
      appId: http.appId,
      method,
      params
    });

    port.receive(httpRequest('1', 'host.handshake'));
    await flush();
    port.receive(httpRequest('2', 'host.http.request', {
      method: 'http.send',
      params: { request: { url: 'https://example.com' } }
    }));
    await flush();

    expect(requestService).toHaveBeenCalledWith('http.send', {
      request: { url: 'https://example.com' }
    });
    expect(port.sent[1]).toMatchObject({ id: '2', result: { ok: true } });

    port.receive(httpRequest('3', 'host.http.request', {
      method: 'data.tabs.list',
      params: {}
    }));
    await flush();
    expect(port.sent[2]).toMatchObject({
      id: '3',
      error: { data: { code: 'HOST_HTTP_METHOD_DENIED' } }
    });

    session.notifyNativeServiceEvent({ sessionId: 'sse-1', generation: 1, message: { kind: 'open' } });
    expect(port.sent.at(-1)).toMatchObject({
      apiVersion: '2.0',
      method: 'host.http.streamEvent',
      params: { sessionId: 'sse-1', generation: 1 }
    });
    session.terminate();
  });

  it('exposes multipart files as opaque tokens and rejects unscoped paths', async () => {
    const port = new FakePort();
    const requestService = vi.fn(async (_method: string, _params: unknown) => ({ ok: true }));
    const copyText = vi.fn(async () => {});
    createPluginHostSession({
      app: http,
      port,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      pickFile: vi.fn(async () => ({ path: '/home/user/private.txt', name: 'private.txt' })),
      copyText,
      requestNativeService: requestService
    });
    const httpRequest = (id: string, method: string, params: unknown = {}): HostRpcMessage => ({
      jsonrpc: '2.0',
      id,
      apiVersion: '2.0',
      appId: http.appId,
      method,
      params
    });

    port.receive(httpRequest('1', 'host.handshake'));
    await flush();
    port.receive(httpRequest('2', 'host.http.pickFile'));
    await flush();
    const selection = (port.sent[1] as { result: { token: string; name: string } }).result;
    expect(selection.name).toBe('private.txt');
    expect(selection.token).not.toContain('/home/user');

    port.receive(httpRequest('copy', 'host.http.copyText', { text: 'curl example.com' }));
    await flush();
    expect(copyText).toHaveBeenCalledWith('curl example.com');

    port.receive(httpRequest('3', 'host.http.request', {
      method: 'http.send',
      params: {
        request: {
          bodyType: 'multipart',
          multipartFields: [{ key: 'file', kind: 'file', value: selection.token, enabled: true }]
        }
      }
    }));
    await flush();
    expect(requestService).toHaveBeenLastCalledWith('http.send', {
      request: {
        bodyType: 'multipart',
        multipartFields: [{ key: 'file', kind: 'file', value: '/home/user/private.txt', enabled: true }]
      }
    });

    port.receive(httpRequest('4', 'host.http.request', {
      method: 'http.send',
      params: {
        request: {
          bodyType: 'multipart',
          multipartFields: [{ key: 'file', kind: 'file', value: '/etc/passwd', enabled: true }]
        }
      }
    }));
    await flush();
    expect(port.sent.at(-1)).toMatchObject({
      id: '4',
      error: { data: { code: 'HOST_HTTP_FILE_TOKEN_REQUIRED' } }
    });
    expect(requestService).toHaveBeenCalledTimes(1);
  });

  it('delivers a legal five MiB stream snapshot over Host API 2', async () => {
    const port = new FakePort();
    const session = createPluginHostSession({
      app: http,
      port,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      requestNativeService: vi.fn(async () => ({ body: 'x'.repeat(5 * 1024 * 1024) }))
    });
    const httpRequest = (id: string, method: string, params: unknown = {}): HostRpcMessage => ({
      jsonrpc: '2.0', id, apiVersion: '2.0', appId: http.appId, method, params
    });

    port.receive(httpRequest('1', 'host.handshake'));
    await flush();
    port.receive(httpRequest('2', 'host.http.stream', {
      method: 'stream.snapshot', params: { sessionId: 'stream-1' }
    }));
    await flush();

    expect(port.sent.at(-1)).toMatchObject({ id: '2', result: { body: expect.any(String) } });
    session.terminate();
  });

  it('requires a handshake and exposes only declared capabilities', async () => {
    const port = new FakePort();
    const session = createPluginHostSession({
      app: codec,
      port,
      sessionId: 'session-1',
      correlationId: 'correlation-1',
      theme: () => 'dark',
      notify: async () => {},
      saveFile: async () => ({ cancelled: false })
    });

    port.receive(request('1', 'host.theme.get'));
    await flush();
    expect(port.sent[0]).toMatchObject({
      id: '1',
      error: { data: { code: 'HOST_HANDSHAKE_REQUIRED' } }
    });

    port.receive(request('2', 'host.handshake'));
    await flush();
    expect(port.sent[1]).toMatchObject({
      id: '2',
      result: {
        apiVersion: '1.0',
        sessionId: 'session-1',
        correlationId: 'correlation-1',
        capabilities: ['host.theme.read'],
        metadata: { appId: codec.appId, name: codec.name, version: codec.version },
        theme: 'dark'
      }
    });

    port.receive(request('3', 'host.file.save', { suggestedName: 'codec.txt', content: 'x' }));
    await flush();
    expect(port.sent[2]).toMatchObject({
      id: '3',
      error: { data: { code: 'HOST_PERMISSION_DENIED' } }
    });
    session.terminate();
  });

  it('reports a completed handshake only after posting the successful response', async () => {
    const port = new FakePort();
    const sequence: string[] = [];
    port.onPost = () => sequence.push('response');
    createPluginHostSession({
      app: codec,
      port,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      onHandshake: () => sequence.push('callback')
    });

    port.receive(request('1', 'host.handshake'));
    await vi.waitFor(() => expect(sequence).toHaveLength(2));

    expect(sequence).toEqual(['response', 'callback']);
  });

  it('pushes theme changes after the handshake', async () => {
    const port = new FakePort();
    const session = createPluginHostSession({
      app: codec,
      port,
      theme: () => 'light',
      notify: async () => {},
      saveFile: async () => ({ cancelled: false })
    });
    port.receive(request('1', 'host.handshake'));
    await flush();

    session.notifyTheme('dark');

    expect(port.sent.at(-1)).toEqual({
      jsonrpc: '2.0',
      apiVersion: '1.0',
      appId: codec.appId,
      method: 'host.theme.changed',
      params: { theme: 'dark' }
    });
    session.terminate();
  });
});


describe('frame resource bridge', () => {
  const image: InstalledPlugin = {
    ...clipboard, appId: 'com.attson.image', permissions: ['host.image.process', 'host.ui.shortcuts', 'host.ui.auxiliary'],
  };
  async function call(app: InstalledPlugin, method: string, params: unknown, adapter: (resourceId: string) => Promise<unknown>) {
    const port = new FakePort();
    createPluginHostSession({ app, port, theme: () => 'dark', notify: vi.fn(), saveFile: vi.fn(),
      ...{ frameOrigin: 'http://127.0.0.1:1234', resolveResource: adapter, releaseResource: adapter, shortcutState: () => adapter('') } });
    const send = (id: string, name: string, value: unknown = {}) => port.receive({
      jsonrpc: '2.0', id, apiVersion: '2.0', appId: app.appId, method: name, params: value
    });
    send('handshake', 'host.handshake'); await flush();
    send('resource', method, params); await flush();
    return port.sent.at(-1);
  }
  it('resolves opaque IDs and exposes only the path-free frame descriptor', async () => {
    const resource = { resourceId: 'opaque-id', url: 'http://127.0.0.1:1234/token/__host_resources/random', mime: 'image/png', byteLength: 10 };
    const result = await call(image, 'host.resources.resolve', { resourceId: 'opaque-id' }, async () => resource);
    expect(result).toMatchObject({ id: 'resource', result: resource });
  });
  it('rejects caller paths, extra fields, other apps and permission loss', async () => {
    for (const params of [{ resourceId: '/private/file' }, { resourceId: 'id', path: '/private/file' }, { resourceId: 'a'.repeat(129) }]) {
      expect(await call(image, 'host.resources.resolve', params, async () => ({ leaked: true }))).toMatchObject({ error: { data: { code: 'HOST_INVALID_PARAMS' } } });
    }
    expect(await call(clipboard, 'host.resources.resolve', { resourceId: 'id' }, async () => ({}))).toMatchObject({ error: { data: { code: 'HOST_PERMISSION_DENIED' } } });
    expect(await call({ ...image, permissions: [] }, 'host.resources.release', { resourceId: 'id' }, async () => ({}))).toMatchObject({ error: { data: { code: 'HOST_PERMISSION_DENIED' } } });
  });
  it('scrubs private descriptors and errors, and caps Image envelopes at 2 MiB', async () => {
    expect(await call(image, 'host.resources.resolve', { resourceId: 'id' }, async () => ({ path: '/private/secret' }))).toMatchObject({ error: { data: { code: 'HOST_RESOURCE_INVALID' } } });
    const failed = await call(image, 'host.resources.resolve', { resourceId: 'id' }, async () => { throw new Error('/private/secret'); });
    expect(JSON.stringify(failed)).not.toContain('/private/secret');
    expect(await call(image, 'host.resources.resolve', { resourceId: 'id', ignored: 'x'.repeat(2 * 1024 * 1024) }, async () => ({}))).toMatchObject({ error: { data: { code: 'HOST_MESSAGE_TOO_LARGE' } } });
  });
  it('provides generic shortcut state for declared targets and scrubs failures', async () => {
    const state = { available: false, unavailableReason: 'Global shortcuts are unavailable in this Wayland session', registrationError: null,
      entries: [{ id: 'capture', windowId: 'history', systemShortcutCommand: 'attool --plugin-window com.attson.image/history' }] };
    expect(await call(image, 'host.shortcuts.getState', {}, async () => state)).toMatchObject({ result: state });
    expect(await call(image, 'host.shortcuts.getState', { payload: {} }, async () => state)).toMatchObject({ error: { data: { code: 'HOST_INVALID_PARAMS' } } });
    const response = await call(image, 'host.shortcuts.getState', {}, async () => { throw new Error('/private/secret'); });
    expect(JSON.stringify(response)).not.toContain('/private/secret');
  });
  it('rejects resource origins, bounds and dimensions that violate the frame contract', async () => {
    const base = { resourceId: 'id', url: 'http://127.0.0.1:1234/token/__host_resources/random', mime: 'image/png', byteLength: 10 };
    for (const change of [{ url: 'http://127.0.0.1:9999/token/__host_resources/random' }, { byteLength: 51 * 1024 * 1024 }, { width: 40000, height: 1 }, { width: 1 }, { width: 'private', height: 'private' }]) {
      expect(await call(image, 'host.resources.resolve', { resourceId: 'id' }, async () => ({ ...base, ...change }))).toMatchObject({ error: { data: { code: 'HOST_RESOURCE_INVALID' } } });
    }
  });

  it('validates video.media.download and video downloaded file open/reveal Host APIs', async () => {
    const videoApp: InstalledPlugin = {
      ...http,
      appId: 'com.attson.video',
      name: '视频链接抽取',
      permissions: ['host.theme.read', 'host.video.extract', 'host.clipboard.write', 'host.external.open', 'host.app.activate']
    };
    const port = new FakePort();
    const requestNativeService = vi.fn(async (method: string, params: unknown) => {
      expect(method).toBe('video.media.download');
      expect(params).toEqual({
        items: [
          {
            url: 'https://v95-aw-web.douyinvod.com/clip.mp4',
            filenameHint: 'demo',
            platform: 'douyin',
            kind: 'video'
          }
        ]
      });
      return { directory: '/home/user/Downloads', files: ['/home/user/Downloads/demo.mp4'] };
    });
    const openVideoDownloadedFile = vi.fn(async (path: string) => {
      if (path.endsWith('.sh')) {
        throw { code: 'DOWNLOAD_DISALLOWED_FILE_TYPE', message: '仅允许直接打开媒体或字幕文件' };
      }
    });
    const revealVideoDownloadedFile = vi.fn(async () => undefined);

    createPluginHostSession({
      app: videoApp,
      port,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      requestNativeService,
      openVideoDownloadedFile,
      revealVideoDownloadedFile
    });

    const send = (id: string, method: string, params: unknown = {}) => port.receive({
      jsonrpc: '2.0',
      id,
      apiVersion: '2.0',
      appId: videoApp.appId,
      method,
      params
    });

    send('hs', 'host.handshake');
    await flush();

    send('dl-ok', 'host.video.extract', {
      method: 'video.media.download',
      params: {
        items: [
          {
            url: 'https://v95-aw-web.douyinvod.com/clip.mp4',
            filenameHint: 'demo',
            platform: 'douyin',
            kind: 'video'
          }
        ]
      }
    });
    await flush();
    expect(port.sent.at(-1)).toMatchObject({
      id: 'dl-ok',
      result: { directory: '/home/user/Downloads', files: ['/home/user/Downloads/demo.mp4'] }
    });

    send('dl-dir-denied', 'host.video.extract', {
      method: 'video.media.download',
      params: {
        directory: '/tmp/evil',
        items: [{ url: 'https://v95-aw-web.douyinvod.com/clip.mp4' }]
      }
    });
    await flush();
    expect(port.sent.at(-1)).toMatchObject({
      id: 'dl-dir-denied',
      error: { data: { code: 'HOST_INVALID_PARAMS' } }
    });

    send('dl-bad-platform', 'host.video.extract', {
      method: 'video.media.download',
      params: {
        items: [{ url: 'https://v95-aw-web.douyinvod.com/clip.mp4', platform: 'bad\r\nheader' }]
      }
    });
    await flush();
    expect(port.sent.at(-1)).toMatchObject({
      id: 'dl-bad-platform',
      error: { data: { code: 'HOST_INVALID_PARAMS' } }
    });

    send('open-ok', 'host.video.openDownloadedFile', { path: '/home/user/Downloads/demo.mp4' });
    await flush();
    expect(port.sent.at(-1)).toMatchObject({ id: 'open-ok', result: { opened: true } });

    send('open-sh', 'host.video.openDownloadedFile', { path: '/home/user/Downloads/evil.sh' });
    await flush();
    expect(port.sent.at(-1)).toMatchObject({
      id: 'open-sh',
      error: { data: { code: 'DOWNLOAD_DISALLOWED_FILE_TYPE' } }
    });

    send('reveal-ok', 'host.video.revealDownloadedFile', { path: '/home/user/Downloads/demo.mp4' });
    await flush();
    expect(port.sent.at(-1)).toMatchObject({ id: 'reveal-ok', result: { revealed: true } });
    expect(revealVideoDownloadedFile).toHaveBeenCalledWith('/home/user/Downloads/demo.mp4');
  });

  it('validates same-origin video preview stream creation, release, and fail-closed origin checks', async () => {
    const videoApp: InstalledPlugin = {
      ...http,
      appId: 'com.attson.video',
      name: '视频链接抽取',
      permissions: ['host.theme.read', 'host.video.extract']
    };
    const port = new FakePort();
    const createVideoPreviewStream = vi.fn(async (input: { url: string; platform?: string }) => ({
      streamId: '11111111-1111-4111-8111-111111111111',
      streamUrl: input.url.includes('evil-origin')
        ? 'http://127.0.0.1:9999/session/tok/__host_streams/11111111-1111-4111-8111-111111111111'
        : 'http://127.0.0.1:1234/session/tok/__host_streams/11111111-1111-4111-8111-111111111111'
    }));
    const releaseVideoPreviewStream = vi.fn(async () => undefined);

    createPluginHostSession({
      app: videoApp,
      port,
      frameOrigin: 'http://127.0.0.1:1234',
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      createVideoPreviewStream,
      releaseVideoPreviewStream
    });

    const send = (id: string, method: string, params: unknown = {}) => port.receive({
      jsonrpc: '2.0',
      id,
      apiVersion: '2.0',
      appId: videoApp.appId,
      method,
      params
    });

    send('hs', 'host.handshake');
    await flush();

    send('ok', 'host.video.createPreviewStream', {
      url: 'https://v95-aw-web.douyinvod.com/clip.mp4',
      platform: 'douyin'
    });
    await flush();
    expect(port.sent.at(-1)).toMatchObject({
      id: 'ok',
      result: {
        streamId: '11111111-1111-4111-8111-111111111111',
        streamUrl: 'http://127.0.0.1:1234/session/tok/__host_streams/11111111-1111-4111-8111-111111111111'
      }
    });

    send('http-rejected', 'host.video.createPreviewStream', {
      url: 'http://v95-aw-web.douyinvod.com/clip.mp4'
    });
    await flush();
    expect(port.sent.at(-1)).toMatchObject({
      id: 'http-rejected',
      error: { data: { code: 'HOST_INVALID_PARAMS' } }
    });

    send('origin-mismatch', 'host.video.createPreviewStream', {
      url: 'https://evil-origin.example.com/clip.mp4'
    });
    await flush();
    expect(port.sent.at(-1)).toMatchObject({
      id: 'origin-mismatch',
      error: { data: { code: 'HOST_VIDEO_PREVIEW_INVALID' } }
    });

    send('rel', 'host.video.releasePreviewStream', {
      streamId: '11111111-1111-4111-8111-111111111111'
    });
    await flush();
    expect(port.sent.at(-1)).toMatchObject({ id: 'rel', result: { released: true } });
    expect(releaseVideoPreviewStream).toHaveBeenCalledWith('11111111-1111-4111-8111-111111111111');
  });

  it('validates controlled external webview session, extraction, and clear APIs under host.video.extract', async () => {
    const videoApp: InstalledPlugin = {
      ...http,
      appId: 'com.attson.video',
      name: '视频链接抽取',
      permissions: ['host.theme.read', 'host.video.extract']
    };
    const port = new FakePort();
    const openVideoWebviewSession = vi.fn(async () => ({ status: 'authenticated' }));
    const extractVideoWebviewMedia = vi.fn(async (input: { url: string }) => {
      if (input.url.includes('auth')) {
        return { status: 'auth_required', message: '请先登录抖音' };
      }
      if (input.url.includes('evil-media')) {
        return { status: 'ok', title: 'bad', mediaUrl: 'javascript:alert(1)' };
      }
      return {
        status: 'ok',
        title: '测试视频',
        mediaUrl: 'https://v26-web.douyinvod.com/video/test.mp4'
      };
    });
    const clearVideoWebviewSession = vi.fn(async () => undefined);

    createPluginHostSession({
      app: videoApp,
      port,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn(),
      openVideoWebviewSession,
      extractVideoWebviewMedia,
      clearVideoWebviewSession
    });

    const send = (id: string, method: string, params: unknown = {}) => port.receive({
      jsonrpc: '2.0',
      id,
      apiVersion: '2.0',
      appId: videoApp.appId,
      method,
      params
    });

    send('hs', 'host.handshake');
    await flush();

    send('open-ok', 'host.video.webviewOpenSession', {
      partition: 'douyin',
      url: 'https://www.douyin.com/',
      title: '登录抖音',
      expectedCookies: ['sessionid', 'sessionid_ss']
    });
    await flush();
    expect(port.sent.at(-1)).toMatchObject({ id: 'open-ok', result: { status: 'authenticated' } });

    send('open-bad-partition', 'host.video.webviewOpenSession', {
      partition: 'other',
      url: 'https://www.douyin.com/'
    });
    await flush();
    expect(port.sent.at(-1)).toMatchObject({
      id: 'open-bad-partition',
      error: { data: { code: 'HOST_INVALID_PARAMS' } }
    });

    send('extract-ok', 'host.video.webviewExtractMedia', {
      partition: 'douyin',
      url: 'https://www.douyin.com/video/7710637619499093258',
      profile: 'douyin-video',
      timeoutMs: 15000
    });
    await flush();
    expect(port.sent.at(-1)).toMatchObject({
      id: 'extract-ok',
      result: {
        status: 'ok',
        title: '测试视频',
        mediaUrl: 'https://v26-web.douyinvod.com/video/test.mp4'
      }
    });

    send('extract-auth', 'host.video.webviewExtractMedia', {
      partition: 'douyin',
      url: 'https://www.douyin.com/video/auth',
      profile: 'douyin-video'
    });
    await flush();
    expect(port.sent.at(-1)).toMatchObject({
      id: 'extract-auth',
      result: { status: 'auth_required', message: '请先登录抖音' }
    });

    send('extract-float-timeout', 'host.video.webviewExtractMedia', {
      partition: 'douyin',
      url: 'https://www.douyin.com/video/123',
      profile: 'douyin-video',
      timeoutMs: 1234.5
    });
    await flush();
    expect(port.sent.at(-1)).toMatchObject({
      id: 'extract-float-timeout',
      error: { data: { code: 'HOST_INVALID_PARAMS' } }
    });

    send('extract-bad-media', 'host.video.webviewExtractMedia', {
      partition: 'douyin',
      url: 'https://www.douyin.com/video/evil-media',
      profile: 'douyin-video'
    });
    await flush();
    expect(port.sent.at(-1)).toMatchObject({
      id: 'extract-bad-media',
      error: { data: { code: 'HOST_VIDEO_WEBVIEW_RESPONSE_INVALID' } }
    });

    send('clear-ok', 'host.video.webviewClearSession', { partition: 'douyin' });
    await flush();
    expect(port.sent.at(-1)).toMatchObject({ id: 'clear-ok', result: { cleared: true } });
    expect(clearVideoWebviewSession).toHaveBeenCalledWith('douyin');

    // Unavailable callback returns HOST_VIDEO_WEBVIEW_UNAVAILABLE
    const unavailablePort = new FakePort();
    createPluginHostSession({
      app: videoApp,
      port: unavailablePort,
      theme: () => 'dark',
      notify: vi.fn(),
      saveFile: vi.fn()
    });
    unavailablePort.receive({
      jsonrpc: '2.0',
      id: 'u-hs',
      apiVersion: '2.0',
      appId: videoApp.appId,
      method: 'host.handshake',
      params: {}
    });
    await flush();
    unavailablePort.receive({
      jsonrpc: '2.0',
      id: 'u-clear',
      apiVersion: '2.0',
      appId: videoApp.appId,
      method: 'host.video.webviewClearSession',
      params: { partition: 'douyin' }
    });
    await flush();
    expect(unavailablePort.sent.at(-1)).toMatchObject({
      id: 'u-clear',
      error: { data: { code: 'HOST_VIDEO_WEBVIEW_UNAVAILABLE' } }
    });
  });

});
