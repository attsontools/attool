import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { test } from 'node:test';
import { verifyImageManifest, verifyImageArtifacts, verifyImageBinary } from './image-package-policy.mjs';
import { loadCatalogApplication } from './publish-catalog.mjs';

const runtime = JSON.parse(await readFile(new URL('../catalog/image-runtime-policy.json', import.meta.url)));
const windows = {
  'capture-overlay': { entry: 'ui/capture.html', presentation: 'fullscreenOverlay', instancePolicy: 'single' },
  'recording-overlay': { entry: 'ui/recording.html', presentation: 'fullscreenOverlay', instancePolicy: 'single' },
  pin: { entry: 'ui/pin.html', presentation: 'floatingPin', instancePolicy: 'multiple' }
};

function manifest(os = 'macos', arch = 'aarch64') {
  const target = Object.entries(runtime.targets).find(([, value]) => value.os === os && value.arch === arch)[1];
  const service = `native/atimage-service${os === 'windows' ? '.exe' : ''}`;
  const paths = [
    'LICENSE', 'THIRD_PARTY_NOTICES.md', service, 'ui/index.html', 'ui/capture.html',
    'ui/recording.html', 'ui/pin.html', 'runtime/manifest.json',
    `runtime/tesseract/bin/tesseract${os === 'windows' ? '.exe' : ''}`,
    'runtime/tesseract/VERSION',
    ...['eng', 'chi_sim', 'chi_tra', 'jpn'].map(language => `runtime/tesseract/tessdata/${language}.traineddata`),
    ...[...runtime.licenses, ...target.licenses].map(license => `runtime/notices/licenses/${license}-copyright`),
    'runtime/notices/tessdata-LICENSE',
    'runtime/notices/THIRD_PARTY_NOTICES.md',
    ...(os === 'linux' ? [
      'runtime/gstreamer/VERSION',
      ...['libgstapp.so', 'libgstcoreelements.so', 'libgstmatroska.so', 'libgstvideoconvertscale.so', 'libgstvideocrop.so', 'libgstvpx.so'].map(name => `runtime/gstreamer/plugins/${name}`),
      'runtime/gstreamer/lib/libvpx.so.9',
      'runtime/notices/GStreamer-LGPL-2.1.txt',
      'runtime/notices/gstreamer-plugins-base-copyright',
      'runtime/notices/gstreamer-plugins-good-copyright',
      'runtime/notices/libvpx-copyright'
    ] : [])
  ];
  return {
    schemaVersion: 1,
    appId: 'com.attson.image',
    name: 'AT.Image',
    version: '0.1.0-alpha.1',
    publisher: { id: 'com.attson', name: 'Attson', keyId: 'attson-image-2026-01' },
    target: { os, arch },
    hostApi: { min: '2.0.0', max: '2.x' },
    ui: { entry: 'ui/index.html', windows },
    permissions: ['host.theme.read', 'host.ui.auxiliary', 'host.ui.shortcuts', 'host.image.process', 'host.image.capture'],
    nativeService: { entry: service, version: '0.1.0-alpha.1', protocolVersion: 1, lifecycle: 'background', sha256: 'a'.repeat(64) },
    files: Object.fromEntries(paths.map(relative => [relative, 'a'.repeat(64)]))
  };
}

test('Image is a production Catalog application with the fixed Publisher identity', async () => {
  const application = await loadCatalogApplication('com.attson.image');
  assert.equal(application.repository, 'attsontools/atimage');
  assert.equal(application.publisherKeySecret, 'ATIMAGE_PUBLISHER_KEY_ID');
  assert.deepEqual(application.permissions, ['host.theme.read', 'host.ui.auxiliary', 'host.ui.shortcuts', 'host.image.process', 'host.image.capture']);
});

test('Image package policy accepts five target layouts and rejects contract drift', () => {
  for (const [os, arch] of [['macos', 'aarch64'], ['macos', 'x86_64'], ['linux', 'aarch64'], ['linux', 'x86_64'], ['windows', 'x86_64']]) {
    assert.doesNotThrow(() => verifyImageManifest(manifest(os, arch)));
  }
  for (const change of [
    value => { value.name = 'Other'; },
    value => { value.publisher.keyId = 'other'; },
    value => { value.permissions.push('host.file.save'); },
    value => { value.nativeService.lifecycle = 'onDemand'; },
    value => { value.ui.windows.pin.instancePolicy = 'single'; },
    value => { value.files['runtime/unlisted.exe'] = 'a'.repeat(64); },
    value => { delete value.files['runtime/tesseract/tessdata/eng.traineddata']; },
    value => { value.target.arch = 'riscv64'; },
    value => { value.files.LICENSE = 'invalid'; },
    value => { delete value.files['ui/capture.html']; },
    value => { value.nativeService.entry = 'native/other'; }
  ]) {
    const value = structuredClone(manifest());
    change(value);
    assert.throws(() => verifyImageManifest(value), /Image/i);
  }
});

test('Image Catalog artifacts require exactly five immutable version URLs with bounded hashes and sizes', () => {
  const version = '0.1.0-alpha.1';
  const assets = [['macos', 'aarch64'], ['macos', 'x86_64'], ['linux', 'aarch64'], ['linux', 'x86_64'], ['windows', 'x86_64']].map(([os, arch]) => {
    const fileName = `AT.Image_${version}_${os}_${arch}.atpkg`;
    return { os, arch, fileName, url: `https://github.com/attsontools/atimage/releases/download/v${version}/${fileName}`, size: 100, sha256: 'a'.repeat(64) };
  });
  assert.doesNotThrow(() => verifyImageArtifacts('attsontools/atimage', version, assets));
  assert.throws(() => verifyImageArtifacts('attsontools/other', version, assets), /Image/);
  for (const change of [
    value => value.pop(),
    value => { value[0].url = 'https://github.com/attsontools/atimage/releases/latest/download/package.atpkg'; },
    value => { value[0].sha256 = 'bad'; },
    value => { value[0].size = 0; },
    value => { value[0].arch = 'riscv64'; }
  ]) {
    const value = structuredClone(assets);
    change(value);
    assert.throws(() => verifyImageArtifacts('attsontools/atimage', version, value), /Image/);
  }
});

test('Image service and runtime executables match their exact native target', () => {
  for (const [os, arch, machine] of [['macos', 'aarch64', 0x100000c], ['macos', 'x86_64', 0x1000007], ['linux', 'aarch64', 183], ['linux', 'x86_64', 62], ['windows', 'x86_64', 0x8664]]) {
    const bytes = Buffer.alloc(128);
    if (os === 'macos') { bytes.writeUInt32LE(0xfeedfacf, 0); bytes.writeUInt32LE(machine, 4); }
    if (os === 'linux') { bytes.set([0x7f, 0x45, 0x4c, 0x46, 2, 1]); bytes.writeUInt16LE(machine, 18); }
    if (os === 'windows') { bytes.write('MZ'); bytes.writeUInt32LE(64, 0x3c); bytes.writeUInt32LE(0x4550, 64); bytes.writeUInt16LE(machine, 68); }
    assert.doesNotThrow(() => verifyImageBinary(bytes, os, arch));
    assert.throws(() => verifyImageBinary(bytes, 'linux', os === 'linux' && arch === 'aarch64' ? 'x86_64' : 'aarch64'), /Image/);
  }
  assert.throws(() => verifyImageBinary(Buffer.from('untrusted executable'), 'macos', 'aarch64'), /Image/);
});
