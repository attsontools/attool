export const IMAGE_PROCESS_METHODS = [
  'image.compress',
  'image.convert',
  'image.exif.read',
  'image.exif.strip',
  'image.ocr.run',
  'image.file.preview',
  'image.output.write',
  'image.blob.begin',
  'image.blob.append',
  'image.blob.finish',
  'image.blob.cancel'
] as const;

export const IMAGE_CAPTURE_METHODS = [
  'image.capture.capabilities',
  'image.capture.prepare',
  'image.capture.commit',
  'image.capture.ocr',
  'image.capture.pin',
  'image.clipboard.copy',
  'image.capture.shortcut.get',
  'image.capture.shortcut.set',
  'image.recording.shortcut.get',
  'image.recording.shortcut.set',
  'image.recording.capabilities',
  'image.recording.prepare',
  'image.recording.start',
  'image.recording.pause',
  'image.recording.resume',
  'image.recording.stop',
  'image.recording.cancel',
  'image.recording.file.begin',
  'image.recording.file.append',
  'image.recording.file.finish',
  'image.recording.file.cancel',
  'image.recording.save',
  'image.recording.discard'
] as const;

type Check = (value: unknown) => boolean;
type Shape = Record<string, Check>;
const num = (min: number, max: number): Check => value => Number.isSafeInteger(value) && Number(value) >= min && Number(value) <= max;
const real = (min: number, max: number): Check => value => typeof value === 'number' && Number.isFinite(value) && value >= min && value <= max;
const text = (max: number): Check => value => typeof value === 'string' && value.length > 0 && [...value].length <= max && !/[\u0000-\u001f\u007f]/.test(value);
const oneOf = (...values: unknown[]): Check => value => values.includes(value);
const bool: Check = value => typeof value === 'boolean';
const nullable = (check: Check): Check => value => value === null || check(value);
const array = (check: Check, max: number, min = 0): Check => value => Array.isArray(value) && value.length >= min && value.length <= max && value.every(check);
const object = (shape: Shape): Check => value => !!value && typeof value === 'object' && !Array.isArray(value) && Object.keys(value).length === Object.keys(shape).length && Object.entries(shape).every(([key, check]) => Object.hasOwn(value, key) && check((value as Record<string, unknown>)[key]));
const token = text(256);
const id: Check = value => text(128)(value) && /^[a-zA-Z0-9_-]+$/.test(String(value));
const mime = oneOf('image/png', 'image/jpeg', 'image/webp');
const mediaMime = oneOf('image/png', 'image/jpeg', 'image/webp', 'video/webm', 'video/mp4');
const extension = oneOf('webm', 'mp4');
const sha: Check = value => typeof value === 'string' && /^[a-f0-9]{64}$/.test(value);
const boundedChunk = (max: number): Check => value => {
  if (typeof value !== 'string' || !value.length || value.length > Math.ceil(max / 3) * 4 || value.length % 4 || !/^[A-Za-z0-9+/]*={0,2}$/.test(value)) return false;
  const padding = value.endsWith('==') ? 2 : value.endsWith('=') ? 1 : 0;
  return value.length / 4 * 3 - padding <= max;
};
const chunk = boundedChunk(512 * 1024);
const recordingChunk = boundedChunk(1024 * 1024);
const resolution = oneOf('original', '1080', '720');
const options = object({ resolution, frameRate: num(1, 120), systemAudio: bool, microphone: bool });
const region: Check = value => object({ x: num(0, 0xffffffff), y: num(0, 0xffffffff), width: num(1, 32768), height: num(1, 32768) })(value) && Number((value as Record<string, unknown>).width) * Number((value as Record<string, unknown>).height) <= 100000000;
const resourceShape: Shape = { resourceId: id, mime: mediaMime, byteLength: num(1, 4 * 1024 ** 3), width: num(0, 32768), height: num(0, 32768) };
const resource: Check = value => {
  if (!object(resourceShape)(value)) return false;
  const item = value as Record<string, unknown>;
  const width = Number(item.width), height = Number(item.height);
  const video = String(item.mime).startsWith('video/');
  return (width > 0 && height > 0 || video && width === 0 && height === 0)
    && width * height <= 100000000 && Number(item.byteLength) <= (video ? 4 * 1024 ** 3 : 50 * 1024 ** 2);
};
const name: Check = value => text(255)(value) && !/[\\/]/.test(String(value)) && value !== '.' && value !== '..';
const publicText = (max: number): Check => value => typeof value === 'string' && value.length <= max && !/(?:^|[\s"'=])(?:\/[A-Za-z0-9_.-]+\/|[A-Za-z]:[\\/]|file:\/\/)/.test(value);
const requestShapes: Record<string, Shape> = {
  'image.compress': { inputTokens: array(token, 64, 1), outputToken: token, quality: num(1, 100) },
  'image.convert': { inputTokens: array(token, 64, 1), outputToken: token, quality: num(1, 100), targetFormat: oneOf('jpg', 'png', 'webp') },
  'image.exif.read': { inputToken: token }, 'image.exif.strip': { inputToken: token, outputToken: token },
  'image.ocr.run': { inputToken: token, languages: text(64) }, 'image.file.preview': { inputToken: token },
  'image.output.write': { resourceId: id, outputToken: token },
  'image.blob.begin': { mime, byteLength: num(1, 50 * 1024 ** 2) },
  'image.blob.append': { sessionId: id, sequence: num(0, 0xffffffff), base64: chunk },
  'image.blob.finish': { sessionId: id, byteLength: num(1, 50 * 1024 ** 2), sha256: sha },
  'image.blob.cancel': { sessionId: id },
  'image.capture.capabilities': {}, 'image.capture.prepare': { mode: oneOf('screenshot', 'recording') },
  'image.capture.commit': { resourceId: id }, 'image.capture.ocr': { resourceId: id },
  'image.capture.pin': { resourceId: id }, 'image.clipboard.copy': { resourceId: id },
  'image.capture.shortcut.get': {}, 'image.capture.shortcut.set': { shortcut: text(128) },
  'image.recording.shortcut.get': {}, 'image.recording.shortcut.set': { shortcut: text(128) },
  'image.recording.capabilities': {}, 'image.recording.prepare': { source: oneOf('region', 'window', 'fullscreen'), options },
  'image.recording.start': { sessionId: id, region, resolution, frameRate: num(1, 120) },
  'image.recording.pause': { sessionId: id }, 'image.recording.resume': { sessionId: id },
  'image.recording.stop': { sessionId: id }, 'image.recording.cancel': { sessionId: id },
  'image.recording.file.begin': { mime: text(128), extension },
  'image.recording.file.append': { sessionId: id, sequence: num(0, 0xffffffff), base64: recordingChunk },
  'image.recording.file.finish': { sessionId: id, extension, byteLength: num(1, 4 * 1024 ** 3), sha256: sha },
  'image.recording.file.cancel': { sessionId: id }, 'image.recording.save': { resourceId: id, outputToken: token },
  'image.recording.discard': { resourceId: id }
};
export function imagePermission(method: string): 'host.image.process' | 'host.image.capture' | null {
  if ((IMAGE_PROCESS_METHODS as readonly string[]).includes(method)) return 'host.image.process';
  if ((IMAGE_CAPTURE_METHODS as readonly string[]).includes(method)) return 'host.image.capture';
  return null;
}
export function validImageParams(method: string, value: unknown): boolean {
  if (!requestShapes[method] || !object(requestShapes[method]!)(value)) return false;
  const params = value as Record<string, unknown>;
  if (Array.isArray(params.inputTokens) && new Set(params.inputTokens).size !== params.inputTokens.length) return false;
  if (method === 'image.recording.file.begin') {
    const [type, ...parts] = String(params.mime).split(';');
    return type === `video/${params.extension}` && parts.every(part => /^[^=;\s]+\s*=\s*[^=;]+$/.test(part.trim()));
  }
  return true;
}
export function validImageMainActivation(windowId: string, payload: unknown): boolean {
  return windowId === 'capture-overlay' ? object({ source: oneOf('main') })(payload)
    : windowId === 'recording-overlay' && object({ source: oneOf('main'), recordingOptions: options })(payload);
}
export function validImageSelection(kind: 'files' | 'directory' | 'save', value: unknown): boolean {
  if (object({ cancelled: oneOf(true) })(value)) return true;
  return kind === 'files' ? object({ cancelled: oneOf(false), files: array(object({ token, name, mime }), 64, 1) })(value)
    : object({ cancelled: oneOf(false), token, name })(value);
}
const windowRect = object({ owner: publicText(512), title: publicText(2048), x: real(-100000, 100000), y: real(-100000, 100000), width: real(1, 32768), height: real(1, 32768) });
const shortcut = object({ shortcut: text(128), defaultShortcut: text(128), unavailableReason: nullable(publicText(512)), systemShortcutCommand: oneOf(null), registrationError: oneOf(null, 'registrationFailed', 'rollbackFailed', 'unregisterFailed') });
const successItem: Shape = { inputToken: token, inputName: name, outputName: name, originalSize: num(1, 50 * 1024 ** 2) };
const failureItem = object({ inputToken: token, inputName: name, message: publicText(512) });
const results: Record<string, Check> = {
  'image.compress': object({ succeeded: array(object({ ...successItem, compressedSize: num(1, 50 * 1024 ** 2) }), 64), failed: array(failureItem, 64) }),
  'image.convert': object({ succeeded: array(object({ ...successItem, convertedSize: num(1, 50 * 1024 ** 2) }), 64), failed: array(failureItem, 64) }),
  'image.exif.read': array(object({ tag: publicText(128), value: publicText(8192) }), 1024),
  'image.exif.strip': object({ outputName: name }),
  'image.ocr.run': object({ text: publicText(1024 * 1024) }), 'image.capture.ocr': object({ text: publicText(1024 * 1024) }),
  'image.file.preview': object({ ...resourceShape, name }),
  'image.output.write': object({ name, byteLength: num(1, 4 * 1024 ** 3) }),
  'image.recording.save': object({ name, byteLength: num(1, 4 * 1024 ** 3) }),
  'image.blob.begin': object({ sessionId: id }), 'image.recording.file.begin': object({ sessionId: id }),
  'image.blob.append': object({ bytesWritten: num(1, 50 * 1024 ** 2) }), 'image.recording.file.append': object({ bytesWritten: num(1, 4 * 1024 ** 3) }),
  'image.blob.finish': resource, 'image.capture.commit': resource, 'image.recording.file.finish': resource, 'image.recording.stop': resource,
  'image.capture.capabilities': object({ screenshot: bool, ocr: bool }),
  'image.capture.prepare': object({ ...resourceShape, screenX: real(-100000, 100000), screenY: real(-100000, 100000), screenWidth: real(1, 32768), screenHeight: real(1, 32768), usableHeight: real(1, 32768), coversSystemUi: bool, scaleFactor: real(0.1, 10), windows: array(windowRect, 1024) }),
  'image.capture.shortcut.get': shortcut, 'image.capture.shortcut.set': shortcut, 'image.recording.shortcut.get': shortcut, 'image.recording.shortcut.set': shortcut,
  'image.recording.capabilities': object({ supported: bool, systemAudioSupported: bool, microphoneSupported: bool, windowSupported: bool }),
  'image.recording.prepare': object({ sessionId: id, sourceLabel: publicText(512), sourceWidth: num(1, 32768), sourceHeight: num(1, 32768), preview: resource })
};
export async function publicImageResult(method: string, value: unknown, resolve?: (id: string) => Promise<unknown>): Promise<unknown> {
  const check = results[method] ?? oneOf(null);
  if (!check(value)) throw new Error('IMAGE_SERVICE_RESPONSE_INVALID');
  if (value && typeof value === 'object' && !Array.isArray(value)) {
    const result = value as Record<string, unknown>;
    if (Object.hasOwn(result, 'resourceId')) {
      if (!resource(Object.fromEntries(Object.keys(resourceShape).map(key => [key, result[key]])))) throw new Error('IMAGE_SERVICE_RESPONSE_INVALID');
      const expectedMime = method.startsWith('image.recording.') ? String(result.mime).startsWith('video/') : String(result.mime).startsWith('image/');
      if (!expectedMime || (method === 'image.capture.prepare' || method === 'image.capture.commit') && result.mime !== 'image/png') throw new Error('IMAGE_SERVICE_RESPONSE_INVALID');
      const resolved = resolve ? await resolve(String(result.resourceId)) : null;
      if (!resolved || typeof resolved !== 'object') throw new Error('HOST_RESOURCE_INVALID');
      const frame = resolved as Record<string, unknown>;
      if (frame.resourceId !== result.resourceId || frame.mime !== result.mime || frame.byteLength !== result.byteLength
        || frame.width !== undefined && frame.width !== result.width || frame.height !== undefined && frame.height !== result.height) {
        throw new Error('HOST_RESOURCE_INVALID');
      }
      return { ...result, resourceUrl: frame.url };
    }
    if (Object.hasOwn(result, 'preview')) return { ...result, preview: await publicImageResult('image.blob.finish', result.preview, resolve) };
  }
  return value;
}
export const IMAGE_ERROR_CODES: ReadonlySet<string> = new Set([
  'IMAGE_BLOB_CHECKSUM_MISMATCH',
  'IMAGE_BLOB_CHUNK_INVALID',
  'IMAGE_BLOB_CHUNK_TOO_LARGE',
  'IMAGE_BLOB_CONTENT_INVALID',
  'IMAGE_BLOB_DIMENSIONS_INVALID',
  'IMAGE_BLOB_IO_FAILED',
  'IMAGE_BLOB_LENGTH_MISMATCH',
  'IMAGE_BLOB_NOT_FOUND',
  'IMAGE_BLOB_SEQUENCE_INVALID',
  'IMAGE_BLOB_STALE',
  'IMAGE_CAPTURE_CANCELLED',
  'IMAGE_CAPTURE_FAILED',
  'IMAGE_CAPTURE_FORMAT_UNSUPPORTED',
  'IMAGE_CAPTURE_MODE_UNAVAILABLE',
  'IMAGE_CAPTURE_NOT_IMPLEMENTED',
  'IMAGE_CAPTURE_PERMISSION_REQUIRED',
  'IMAGE_CLIPBOARD_FAILED',
  'IMAGE_DATA_DIRECTORY_UNAVAILABLE',
  'IMAGE_DIMENSIONS_INVALID',
  'IMAGE_EVENT_FAILED',
  'IMAGE_EXIF_FAILED',
  'IMAGE_EXIF_UNSUPPORTED',
  'IMAGE_INVALID_PARAMS',
  'IMAGE_OCR_CANCELLED',
  'IMAGE_OCR_FAILED',
  'IMAGE_OCR_LANGUAGE_UNSUPPORTED',
  'IMAGE_OCR_OUTPUT_TOO_LARGE',
  'IMAGE_OCR_RUNTIME_INVALID',
  'IMAGE_OCR_TIMEOUT',
  'IMAGE_OCR_UNAVAILABLE',
  'IMAGE_OUTPUT_FAILED',
  'IMAGE_PROCESSING_FAILED',
  'IMAGE_RECORDING_ACTIVE',
  'IMAGE_RECORDING_BACKEND_FAILED',
  'IMAGE_RECORDING_CHECKSUM_MISMATCH',
  'IMAGE_RECORDING_CHUNK_INVALID',
  'IMAGE_RECORDING_CHUNK_SEQUENCE_INVALID',
  'IMAGE_RECORDING_CHUNK_TOO_LARGE',
  'IMAGE_RECORDING_CONTENT_INVALID',
  'IMAGE_RECORDING_FAILED',
  'IMAGE_RECORDING_INTERRUPTED',
  'IMAGE_RECORDING_IO_FAILED',
  'IMAGE_RECORDING_LENGTH_MISMATCH',
  'IMAGE_RECORDING_MICROPHONE_UNAVAILABLE',
  'IMAGE_RECORDING_REGION_INVALID',
  'IMAGE_RECORDING_RESOURCE_INVALID',
  'IMAGE_RECORDING_SESSION_INVALID',
  'IMAGE_RECORDING_STATE_INVALID',
  'IMAGE_RECORDING_SYSTEM_AUDIO_UNAVAILABLE',
  'IMAGE_RECORDING_TOO_LARGE',
  'IMAGE_RECORDING_UNAVAILABLE',
  'IMAGE_RECORDING_WINDOW_UNAVAILABLE',
  'IMAGE_REQUEST_TOO_LARGE',
  'IMAGE_RESOURCE_EXPIRED',
  'IMAGE_RESOURCE_INVALID',
  'IMAGE_RESOURCE_NOT_FOUND',
  'IMAGE_RESOURCE_STALE',
  'IMAGE_SELECTION_INVALID',
  'IMAGE_SERVICE_ACCEPT_FAILED',
  'IMAGE_SERVICE_ALREADY_RUNNING',
  'IMAGE_SERVICE_ARGUMENT_INVALID',
  'IMAGE_SERVICE_AUTH_FAILED',
  'IMAGE_SERVICE_CONNECT_FAILED',
  'IMAGE_SERVICE_DISCONNECTED',
  'IMAGE_SERVICE_ENDPOINT_INVALID',
  'IMAGE_SERVICE_ENDPOINT_READ_FAILED',
  'IMAGE_SERVICE_ENDPOINT_WRITE_FAILED',
  'IMAGE_SERVICE_FAILED',
  'IMAGE_SERVICE_HANDSHAKE_FAILED',
  'IMAGE_SERVICE_HANDSHAKE_TIMEOUT',
  'IMAGE_SERVICE_LEASE_FAILED',
  'IMAGE_SERVICE_NOT_CONNECTED',
  'IMAGE_SERVICE_NOT_RUNNING',
  'IMAGE_SERVICE_RECOVERY_FAILED',
  'IMAGE_SERVICE_REQUEST_INVALID',
  'IMAGE_SERVICE_REQUEST_TIMEOUT',
  'IMAGE_SERVICE_REQUEST_TOO_LARGE',
  'IMAGE_SERVICE_RESPONSE_INVALID',
  'IMAGE_SERVICE_RESPONSE_TOO_LARGE',
  'IMAGE_SERVICE_START_FAILED',
  'IMAGE_SERVICE_START_TIMEOUT',
  'IMAGE_SERVICE_STOPPED',
  'IMAGE_SERVICE_VERSION_UNSUPPORTED',
  'IMAGE_SETTINGS_FAILED',
  'IMAGE_SHORTCUT_ACK_INVALID',
  'IMAGE_SHORTCUT_CONFLICT',
  'IMAGE_SHORTCUT_INVALID',
  'NATIVE_SERVICE_METHOD_NOT_FOUND',
]);
export function imageErrorCode(error: unknown): string {
  const record = error && typeof error === 'object' ? error as Record<string, unknown> : null;
  const code = record?.stableCode ?? record?.code ?? (error instanceof Error ? error.message : null);
  switch (code) {
    case 'NATIVE_SERVICE_NOT_CONNECTED': return 'IMAGE_SERVICE_NOT_CONNECTED';
    case 'NATIVE_SERVICE_DISCONNECTED': return 'IMAGE_SERVICE_DISCONNECTED';
    case 'NATIVE_SERVICE_REQUEST_TIMEOUT': return 'IMAGE_SERVICE_REQUEST_TIMEOUT';
    case 'HOST_RESOURCE_INVALID': return 'HOST_RESOURCE_INVALID';
    default: return typeof code === 'string' && IMAGE_ERROR_CODES.has(code) ? code : 'IMAGE_SERVICE_FAILED';
  }
}
export function publicImageEvent(value: unknown): unknown | null {
  if (!value || typeof value !== 'object') return null;
  const event = value as Record<string, unknown>;
  if (event.type === 'image.resource.release') return object({ type: oneOf(event.type), resourceId: id })(event) ? event : null;
  if (event.type === 'image.recording.completed') return object({ type: oneOf(event.type), ...resourceShape })(event) && String(event.mime).startsWith('video/') && resource(Object.fromEntries(Object.keys(resourceShape).map(key => [key, event[key]]))) ? event : null;
  if (event.type === 'image.capture.failed' || event.type === 'image.recording.error') {
    const shape: Shape = { type: oneOf(event.type), code: value => typeof value === 'string' && IMAGE_ERROR_CODES.has(value), message: value => typeof value === 'string' && value.length <= 512 };
    if (event.type === 'image.recording.error') shape.sessionId = id;
    return object(shape)(event) ? { ...event, message: 'Image service operation failed' } : null;
  }
  return null;
}
