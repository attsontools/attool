import { describe, expect, it, vi } from 'vitest';
import { createPluginHostSession, type HostMessagePort, type HostRpcMessage } from './pluginHost';
import type { InstalledPlugin } from './types';

const app: InstalledPlugin = {
  appId: 'com.attson.image', name: 'AT.Image', version: '0.1.0-alpha.0',
  publisherId: 'com.attson', publisherName: 'Attson', publisherKeyId: 'attson-image-2026-01',
  entry: 'ui/index.html', enabled: true, installedAt: '',
  permissions: ['host.theme.read', 'host.ui.auxiliary', 'host.ui.shortcuts', 'host.image.process', 'host.image.capture'],
  windows: {
    'capture-overlay': { entry: 'ui/capture.html', presentation: 'fullscreenOverlay' },
    'recording-overlay': { entry: 'ui/recording.html', presentation: 'fullscreenOverlay' },
    pin: { entry: 'ui/pin.html', presentation: 'floatingPin', instancePolicy: 'multiple' }
  },
  nativeService: { entry: 'native/atimage-service', version: '0.1.0-alpha.0', sha256: 'a'.repeat(64), protocolVersion: 1, lifecycle: 'background' }
};
class Port implements HostMessagePort {
  onmessage: HostMessagePort['onmessage'] = null;
  sent: HostRpcMessage[] = [];
  start() {} close() {}
  postMessage(value: HostRpcMessage) { this.sent.push(value); }
}
async function setup(extra: Partial<Parameters<typeof createPluginHostSession>[0]> = {}) {
  const port = new Port();
  const native = vi.fn(async () => null as unknown);
  const session = createPluginHostSession({ app, port, theme: () => 'dark', notify: vi.fn(), saveFile: vi.fn(), requestNativeService: native, ...extra });
  let id = 0;
  const call = async (method: string, params: unknown = {}) => {
    const requestId = String(++id);
    port.onmessage?.({ data: { jsonrpc: '2.0', apiVersion: '2.0', appId: app.appId, id: requestId, method, params } } as MessageEvent<HostRpcMessage>);
    await new Promise(resolve => setTimeout(resolve, 0));
    return port.sent.find(value => 'id' in value && value.id === requestId) as any;
  };
  await call('host.handshake');
  return { call, port, session, native };
}

describe('Image Host boundary', () => {
  it('dispatches process/capture only through their exact permission sets', async () => {
    const { call, native } = await setup();
    expect(await call('host.image.process', { method: 'image.blob.cancel', params: { sessionId: 'blob-1' } })).toMatchObject({ result: null });
    expect(await call('host.image.capture', { method: 'image.recording.pause', params: { sessionId: 'recording-1' } })).toMatchObject({ result: null });
    for (const [host, method] of [['host.image.process', 'image.capture.prepare'], ['host.image.capture', 'image.blob.begin'], ['host.image.process', 'image.readPath']]) {
      expect((await call(host, { method, params: {} })).error.data.code).toBe('HOST_IMAGE_METHOD_DENIED');
    }
    expect(native).toHaveBeenCalledTimes(2);
  });
  it('rejects malformed chunks, formats, batches, dimensions and envelopes before dispatch', async () => {
    const { call, native } = await setup();
    for (const [method, params] of [
      ['image.blob.begin', { mime: 'image/svg+xml', byteLength: 20 }],
      ['image.blob.append', { sessionId: 'id', sequence: -1, base64: 'YQ==' }],
      ['image.blob.append', { sessionId: 'id', sequence: 0, base64: 'YQ==' + 'x'.repeat(800000) }],
      ['image.convert', { inputTokens: Array(65).fill('token'), outputToken: 'out', quality: 80, targetFormat: 'png' }],
      ['image.recording.start', { sessionId: 'id', region: { x: 0, y: 0, width: 32768, height: 32768 }, resolution: 'original', frameRate: 30 }],
      ['image.capture.prepare', { mode: 'screenshot', path: '/private/image' }]
    ] as const) {
      const host = method.startsWith('image.recording.') || method.startsWith('image.capture.') ? 'host.image.capture' : 'host.image.process';
      expect((await call(host, { method, params })).error.data.code).toBe('IMAGE_INVALID_PARAMS');
    }
    expect((await call('host.image.process', { method: 'image.blob.append', params: { base64: 'x'.repeat(2 * 1024 * 1024) } })).error.data.code).toBe('HOST_MESSAGE_TOO_LARGE');
    expect(native).not.toHaveBeenCalled();
  });
  it('only forwards exact public results and stable errors', async () => {
    const { call, native } = await setup();
    native.mockResolvedValueOnce({ text: 'recognized', path: '/private/cache' });
    expect((await call('host.image.capture', { method: 'image.capture.ocr', params: { resourceId: 'resource-1' } })).error.data.code).toBe('IMAGE_SERVICE_RESPONSE_INVALID');
    native.mockRejectedValueOnce({ code: 'IMAGE_OCR_FAILED', message: '/Users/private/image.png' });
    const failure = await call('host.image.capture', { method: 'image.capture.ocr', params: { resourceId: 'resource-1' } });
    expect(failure.error.data.code).toBe('IMAGE_OCR_FAILED');
    expect(JSON.stringify(failure)).not.toContain('/Users');
    native.mockRejectedValueOnce({ code: 'IMAGE_MADE_UP', message: 'arbitrary' });
    expect((await call('host.image.capture', { method: 'image.capture.ocr', params: { resourceId: 'resource-1' } })).error.data.code).toBe('IMAGE_SERVICE_FAILED');
  });
  it('delivers exact Image event schemas and drops unexpected fields', async () => {
    const { session, port } = await setup();
    session.notifyNativeServiceEvent({ type: 'image.resource.release', resourceId: 'resource-1' });
    expect(port.sent.at(-1)).toMatchObject({ method: 'host.image.event', params: { type: 'image.resource.release', resourceId: 'resource-1' } });
    const count = port.sent.length;
    for (const event of [
      { type: 'image.resource.release', resourceId: 'resource-1', path: '/private' },
      { type: 'image.recording.error', sessionId: 'id', code: 'IMAGE_UNKNOWN', message: '/private' },
      { type: 'image.something', text: 'anything' }
    ]) session.notifyNativeServiceEvent(event);
    expect(port.sent).toHaveLength(count);
  });
  it('accepts only Task 8 main activation payloads and blocks caller pin activation', async () => {
    const open = vi.fn(async () => ({ opened: true }));
    const { call } = await setup({ openAuxiliaryWindow: open });
    expect((await call('host.ui.open', { windowId: 'capture-overlay', payload: { source: 'main' } })).result).toEqual({ opened: true });
    expect((await call('host.ui.open', { windowId: 'recording-overlay', payload: { source: 'main', recordingOptions: { resolution: '1080', frameRate: 60, systemAudio: false, microphone: true } } })).result).toEqual({ opened: true });
    for (const [windowId, payload] of [
      ['capture-overlay', { source: 'main', recordingOptions: {} }], ['capture-overlay', { source: 'globalShortcut' }],
      ['recording-overlay', { source: 'main' }], ['recording-overlay', { source: 'main', recordingOptions: { resolution: '4k', frameRate: 500, systemAudio: false, microphone: false } }],
      ['pin', { resourceId: 'resource-1' }]
    ]) expect(await call('host.ui.open', { windowId, payload })).toMatchObject({ error: { data: { code: 'IMAGE_INVALID_PARAMS' } } });
    expect(open).toHaveBeenCalledTimes(2);
  });
});

describe('Image resource and dialog privacy', () => {
  it('resolves service resources into this frame and never forwards private descriptors', async () => {
    const resource = { resourceId: 'resource-1', mime: 'image/png', byteLength: 4, width: 2, height: 2 };
    const resolveResource = vi.fn(async () => ({ resourceId: 'resource-1', mime: 'image/png', byteLength: 4, url: 'http://127.0.0.1:1234/frame/app/__host_resources/token' }));
    const { call, native } = await setup({ resolveResource, frameOrigin: 'http://127.0.0.1:1234' });
    native.mockResolvedValueOnce(resource);
    expect(await call('host.image.process', { method: 'image.blob.finish', params: { sessionId: 'blob-1', byteLength: 4, sha256: 'a'.repeat(64) } })).toMatchObject({ result: { ...resource, url: 'http://127.0.0.1:1234/frame/app/__host_resources/token' } });
    native.mockResolvedValueOnce({ ...resource, generation: 'private-generation', path: '/private/data/media' });
    expect(await call('host.image.process', { method: 'image.blob.finish', params: { sessionId: 'blob-1', byteLength: 4, sha256: 'a'.repeat(64) } })).toMatchObject({ error: { data: { code: 'IMAGE_SERVICE_RESPONSE_INVALID' } } });
    native.mockResolvedValueOnce(resource);
    resolveResource.mockResolvedValueOnce({ ...resource, url: 'http://127.0.0.1:9999/frame/app/__host_resources/token' });
    expect(await call('host.image.process', { method: 'image.blob.finish', params: { sessionId: 'blob-1', byteLength: 4, sha256: 'a'.repeat(64) } })).toMatchObject({ error: { data: { code: 'HOST_RESOURCE_INVALID' } } });
  });
  it('validates path-free selector responses and bounded requests', async () => {
    const pick = vi.fn(async () => ({ cancelled: false, token: 'opaque', name: 'result.png' }) as unknown);
    const { call } = await setup({ pickImageSelection: pick });
    expect(await call('host.image.pickSavePath', { suggestedName: 'result.png' })).toMatchObject({ result: { token: 'opaque', name: 'result.png' } });
    expect(await call('host.image.pickDirectory')).toMatchObject({ result: { token: 'opaque' } });
    pick.mockResolvedValueOnce({ cancelled: false, files: [{ token: 'opaque', name: 'image.png', mime: 'image/png' }] });
    expect(await call('host.image.pickFiles', { multiple: true })).toMatchObject({ result: { files: [{ token: 'opaque', name: 'image.png', mime: 'image/png' }] } });
    pick.mockResolvedValueOnce({ cancelled: false, token: 'opaque', name: 'directory', path: '/private' });
    expect(await call('host.image.pickDirectory')).toMatchObject({ error: { data: { code: 'IMAGE_SERVICE_RESPONSE_INVALID' } } });
    expect(await call('host.image.pickSavePath', { suggestedName: '../result.png' })).toMatchObject({ error: { data: { code: 'IMAGE_INVALID_PARAMS' } } });
  });
});

it('accepts the distinct 512 KiB image and 1 MiB recording chunk limits', async () => {
  const { call, native } = await setup();
  native.mockResolvedValue({ bytesWritten: 1048576 });
  const chunk = 'YWFh'.repeat(Math.floor(1048576 / 3)) + 'YQ==';
  expect(await call('host.image.capture', { method: 'image.recording.file.append', params: { sessionId: 'recording', sequence: 0, base64: chunk } })).toMatchObject({ result: { bytesWritten: 1048576 } });
  expect(await call('host.image.process', { method: 'image.blob.append', params: { sessionId: 'blob', sequence: 0, base64: chunk } })).toMatchObject({ error: { data: { code: 'IMAGE_INVALID_PARAMS' } } });
});

it('requires process permission to select processing inputs and directories', async () => {
  const { call } = await setup({ app: { ...app, permissions: ['host.image.capture'] }, pickImageSelection: async () => ({ cancelled: true }) });
  expect(await call('host.image.pickFiles', { multiple: true })).toMatchObject({ error: { data: { code: 'HOST_PERMISSION_DENIED' } } });
  expect(await call('host.image.pickDirectory')).toMatchObject({ error: { data: { code: 'HOST_PERMISSION_DENIED' } } });
  expect(await call('host.image.pickSavePath', { suggestedName: 'recording.webm' })).toMatchObject({ result: { cancelled: true } });
});

it('rejects duplicate in-flight Image RPC IDs and suppresses cancelled results', async () => {
  let finish!: (value: unknown) => void;
  const native = vi.fn(() => new Promise(resolve => { finish = resolve; }));
  const { port } = await setup({ requestNativeService: native });
  const send = (message: Partial<HostRpcMessage>) => port.onmessage?.({ data: { jsonrpc: '2.0', apiVersion: '2.0', appId: app.appId, ...message } } as MessageEvent<HostRpcMessage>);
  send({ id: 'request-1', method: 'host.image.capture', params: { method: 'image.capture.capabilities', params: {} } });
  send({ id: 'request-1', method: 'host.image.capture', params: { method: 'image.capture.capabilities', params: {} } });
  await new Promise(resolve => setTimeout(resolve, 0));
  expect(native).toHaveBeenCalledTimes(1);
  expect(port.sent.at(-1)).toMatchObject({ error: { data: { code: 'HOST_REQUEST_INVALID' } } });
  send({ method: '$/cancelRequest', params: { id: 'request-1' } });
  finish({ screenshot: true, ocr: true });
  await new Promise(resolve => setTimeout(resolve, 0));
  expect(port.sent.some(value => 'result' in value && 'id' in value && value.id === 'request-1')).toBe(false);
});

it('rejects mismatched resource metadata and method-specific media formats', async () => {
  const resource = { resourceId: 'resource-1', mime: 'image/png', byteLength: 4, width: 2, height: 2 };
  const resolveResource = vi.fn(async () => ({ resourceId: 'resource-1', mime: 'video/mp4', byteLength: 4, url: 'http://127.0.0.1:1234/frame/app/__host_resources/token' }));
  const { call, native } = await setup({ resolveResource, frameOrigin: 'http://127.0.0.1:1234' });
  native.mockResolvedValueOnce(resource);
  expect(await call('host.image.process', { method: 'image.blob.finish', params: { sessionId: 'blob', byteLength: 4, sha256: 'a'.repeat(64) } })).toMatchObject({ error: { data: { code: 'HOST_RESOURCE_INVALID' } } });
  native.mockResolvedValueOnce({ ...resource, mime: 'video/mp4' });
  expect(await call('host.image.process', { method: 'image.blob.finish', params: { sessionId: 'blob', byteLength: 4, sha256: 'a'.repeat(64) } })).toMatchObject({ error: { data: { code: 'IMAGE_SERVICE_RESPONSE_INVALID' } } });
});

it('ignores malformed Image cancellation notifications without throwing', async () => {
  const { port } = await setup();
  expect(() => port.onmessage?.({ data: { jsonrpc: '2.0', apiVersion: '2.0', appId: app.appId, method: '$/cancelRequest', params: null } } as MessageEvent<HostRpcMessage>)).not.toThrow();
});

it('rejects image resources with zero dimensions before frame resolution', async () => {
  const resource = { resourceId: 'resource-1', mime: 'image/png', byteLength: 4, width: 0, height: 2 };
  const resolveResource = vi.fn(async () => ({ ...resource, url: 'http://127.0.0.1:1234/frame/app/__host_resources/token' }));
  const { call, native } = await setup({ resolveResource, frameOrigin: 'http://127.0.0.1:1234' });
  native.mockResolvedValueOnce(resource);
  expect(await call('host.image.process', { method: 'image.blob.finish', params: { sessionId: 'blob', byteLength: 4, sha256: 'a'.repeat(64) } })).toMatchObject({ error: { data: { code: 'IMAGE_SERVICE_RESPONSE_INVALID' } } });
  expect(resolveResource).not.toHaveBeenCalled();
});

it('maps Native Service transport failures to fixed Image error codes', async () => {
  const { call, native } = await setup();
  for (const [code, expected] of [
    ['NATIVE_SERVICE_NOT_CONNECTED', 'IMAGE_SERVICE_NOT_CONNECTED'],
    ['NATIVE_SERVICE_DISCONNECTED', 'IMAGE_SERVICE_DISCONNECTED'],
    ['NATIVE_SERVICE_REQUEST_TIMEOUT', 'IMAGE_SERVICE_REQUEST_TIMEOUT']
  ]) {
    native.mockRejectedValueOnce({ code, message: 'private /Users/service/root' });
    expect(await call('host.image.capture', { method: 'image.recording.pause', params: { sessionId: 'recording' } })).toMatchObject({ error: { data: { code: expected }, message: 'Image service operation failed' } });
  }
});
