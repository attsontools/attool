import { expect, it } from 'vitest';
import { imagePermission, validImageParams, publicImageEvent, IMAGE_ERROR_CODES } from './imageContract';

const process: [string, Record<string, unknown>][] = [
  ['image.compress', { inputTokens: ['input'], outputToken: 'out', quality: 80 }],
  ['image.convert', { inputTokens: ['input'], outputToken: 'out', quality: 80, targetFormat: 'jpg' }],
  ['image.exif.read', { inputToken: 'input' }], ['image.exif.strip', { inputToken: 'input', outputToken: 'out' }],
  ['image.ocr.run', { inputToken: 'input', languages: 'eng+chi_sim' }], ['image.file.preview', { inputToken: 'input' }],
  ['image.output.write', { resourceId: 'resource', outputToken: 'out' }],
  ['image.blob.begin', { mime: 'image/png', byteLength: 1 }], ['image.blob.append', { sessionId: 'blob', sequence: 0, base64: 'YQ==' }],
  ['image.blob.finish', { sessionId: 'blob', byteLength: 1, sha256: 'a'.repeat(64) }], ['image.blob.cancel', { sessionId: 'blob' }]
];
const capture: [string, Record<string, unknown>][] = [
  ['image.capture.capabilities', {}], ['image.capture.prepare', { mode: 'screenshot' }],
  ['image.capture.commit', { resourceId: 'resource' }], ['image.capture.ocr', { resourceId: 'resource' }],
  ['image.capture.pin', { resourceId: 'resource' }], ['image.clipboard.copy', { resourceId: 'resource' }],
  ['image.capture.shortcut.get', {}], ['image.capture.shortcut.set', { shortcut: 'Alt+C' }],
  ['image.recording.shortcut.get', {}], ['image.recording.shortcut.set', { shortcut: 'Alt+R' }],
  ['image.recording.capabilities', {}], ['image.recording.prepare', { source: 'region', options: { resolution: 'original', frameRate: 30, systemAudio: false, microphone: false } }],
  ['image.recording.start', { sessionId: 'recording', region: { x: 0, y: 0, width: 100, height: 100 }, resolution: '1080', frameRate: 120 }],
  ['image.recording.pause', { sessionId: 'recording' }], ['image.recording.resume', { sessionId: 'recording' }],
  ['image.recording.stop', { sessionId: 'recording' }], ['image.recording.cancel', { sessionId: 'recording' }],
  ['image.recording.file.begin', { mime: 'video/webm;codecs=vp8', extension: 'webm' }],
  ['image.recording.file.append', { sessionId: 'recording', sequence: 0, base64: 'YQ==' }],
  ['image.recording.file.finish', { sessionId: 'recording', extension: 'webm', byteLength: 1, sha256: 'b'.repeat(64) }],
  ['image.recording.file.cancel', { sessionId: 'recording' }], ['image.recording.save', { resourceId: 'resource', outputToken: 'out' }],
  ['image.recording.discard', { resourceId: 'resource' }]
];

it.each(process)('accepts the exact process DTO for %s and rejects injected fields', (method, params) => {
  expect(imagePermission(method)).toBe('host.image.process');
  expect(validImageParams(method, params)).toBe(true);
  expect(validImageParams(method, { ...params, path: '/private' })).toBe(false);
});
it.each(capture)('accepts the exact capture DTO for %s and rejects injected fields', (method, params) => {
  expect(imagePermission(method)).toBe('host.image.capture');
  expect(validImageParams(method, params)).toBe(true);
  expect(validImageParams(method, { ...params, handle: 'native' })).toBe(false);
});
it('fails closed for methods outside the 34-method contract', () => {
  for (const method of ['image.capture', 'image.process', 'image.files.read', 'image.resource.resolve', 'image.selection', 'image.recording.finish', 'http.send']) {
    expect(imagePermission(method)).toBeNull();
    expect(validImageParams(method, {})).toBe(false);
  }
});

it('preserves the capture permission code while stripping private native error text', () => {
  expect(IMAGE_ERROR_CODES.has('IMAGE_CAPTURE_PERMISSION_REQUIRED')).toBe(true);
  expect(publicImageEvent({ type: 'image.capture.failed', code: 'IMAGE_CAPTURE_PERMISSION_REQUIRED', message: 'Cannot access /Users/private' })).toEqual({
    type: 'image.capture.failed', code: 'IMAGE_CAPTURE_PERMISSION_REQUIRED', message: 'Image service operation failed'
  });
  expect(publicImageEvent({ type: 'image.capture.failed', code: 'IMAGE_PRIVATE_PERMISSION', message: 'private' })).toBeNull();
});
