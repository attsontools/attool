import { createHash } from 'node:crypto';
import { readFile, stat } from 'node:fs/promises';
import { isDeepStrictEqual } from 'node:util';
import path from 'node:path';

const policy = JSON.parse(await readFile(new URL('../catalog/image-runtime-policy.json', import.meta.url)));
export const IMAGE_PERMISSIONS = ['host.theme.read', 'host.ui.auxiliary', 'host.ui.shortcuts', 'host.image.process', 'host.image.capture'];
export const IMAGE_WINDOWS = {
  'capture-overlay': { entry: 'ui/capture.html', presentation: 'fullscreenOverlay', instancePolicy: 'single' },
  'recording-overlay': { entry: 'ui/recording.html', presentation: 'fullscreenOverlay', instancePolicy: 'single' },
  pin: { entry: 'ui/pin.html', presentation: 'floatingPin', instancePolicy: 'multiple' }
};
function fail() { throw new Error('Image package contract is invalid'); }
function targetFor(manifest) {
  const found = Object.entries(policy.targets).find(([, target]) => target.os === manifest.target?.os && target.arch === manifest.target?.arch);
  if (!found) fail();
  return { triple: found[0], ...found[1] };
}
export function imageRuntimePaths(target) {
  return [
    `tesseract/bin/tesseract${target.os === 'windows' ? '.exe' : ''}`, 'tesseract/VERSION',
    ...policy.tessdata.languages.map(name => `tesseract/tessdata/${name}.traineddata`),
    ...[...policy.licenses, ...target.licenses].map(name => `notices/licenses/${name}-copyright`),
    'notices/tessdata-LICENSE', 'notices/THIRD_PARTY_NOTICES.md',
    ...(target.os === 'linux' ? [
      'gstreamer/VERSION', ...policy.gstreamer.plugins.map(name => `gstreamer/plugins/${name}`),
      ...policy.gstreamer.libraries.map(name => `gstreamer/lib/${name}`),
      'notices/GStreamer-LGPL-2.1.txt', 'notices/gstreamer-plugins-base-copyright',
      'notices/gstreamer-plugins-good-copyright', 'notices/libvpx-copyright'
    ] : [])
  ].sort();
}
export function verifyImageManifest(manifest) {
  const target = targetFor(manifest);
  const service = `native/atimage-service${target.os === 'windows' ? '.exe' : ''}`;
  const required = ['LICENSE', 'THIRD_PARTY_NOTICES.md', service, 'ui/index.html', 'ui/capture.html', 'ui/recording.html', 'ui/pin.html', 'runtime/manifest.json', ...imageRuntimePaths(target).map(file => `runtime/${file}`)];
  if (manifest.schemaVersion !== 1 || manifest.appId !== 'com.attson.image' || manifest.name !== 'AT.Image'
    || !isDeepStrictEqual(manifest.publisher, { id: 'com.attson', name: 'Attson', keyId: 'attson-image-2026-01' })
    || !isDeepStrictEqual(manifest.hostApi, { min: '2.0.0', max: '2.x' })
    || !isDeepStrictEqual(manifest.permissions, IMAGE_PERMISSIONS)
    || !isDeepStrictEqual(manifest.ui, { entry: 'ui/index.html', windows: IMAGE_WINDOWS })
    || !isDeepStrictEqual(manifest.nativeService, { entry: service, version: manifest.version, protocolVersion: 1, lifecycle: 'background', sha256: manifest.files?.[service] })
    || required.some(file => !manifest.files?.[file])
    || Object.entries(manifest.files ?? {}).some(([file, hash]) => !/^[0-9a-f]{64}$/.test(hash) || (!required.includes(file) && !/^ui\/assets\/[A-Za-z0-9_-]+\.(?:js|css|png|svg|webp|woff2?)$/.test(file)))) fail();
}
export async function verifyImagePayload(directory, manifest) {
  verifyImageManifest(manifest);
  const target = targetFor(manifest);
  const service = await readFile(path.join(directory, manifest.nativeService.entry));
  if (service.length < 1 || service.length > 128 * 1024 * 1024) fail();
  verifyImageBinary(service, target.os, target.arch);
  const runtime = JSON.parse(await readFile(path.join(directory, 'runtime/manifest.json'), 'utf8'));
  const { files, ...metadata } = runtime;
  if (!isDeepStrictEqual(metadata, { schemaVersion: 1, target: target.triple, tesseract: policy.tesseract, tessdata: policy.tessdata, ...(target.os === 'linux' ? { gstreamer: policy.gstreamer } : {}) })
    || !isDeepStrictEqual(Object.keys(files ?? {}).sort(), imageRuntimePaths(target))) fail();
  for (const [file, hash] of Object.entries(files)) {
    if (!/^[0-9a-f]{64}$/.test(hash) || manifest.files[`runtime/${file}`] !== hash) fail();
    if (file.startsWith('tesseract/tessdata/') && policy.tessdata.sha256[path.basename(file, '.traineddata')] !== hash) fail();
    if (file === 'notices/tessdata-LICENSE' && hash !== policy.tessdata.licenseSha256) fail();
    const filePath = path.join(directory, 'runtime', file);
    const info = await stat(filePath);
    if (!info.isFile() || info.size < 1 || info.size > 128 * 1024 * 1024) fail();
    const bytes = await readFile(filePath);
    if (bytes.length < 1 || bytes.length > 128 * 1024 * 1024) fail();
    if (createHash('sha256').update(bytes).digest('hex') !== hash) fail();
    if (file.startsWith('tesseract/bin/') || file.startsWith('gstreamer/plugins/') || file.startsWith('gstreamer/lib/')) verifyImageBinary(bytes, target.os, target.arch);
  }
  if (await readFile(path.join(directory, 'runtime/tesseract/VERSION'), 'utf8') !== '5.5.3\n') fail();
  if (target.os === 'linux' && await readFile(path.join(directory, 'runtime/gstreamer/VERSION'), 'utf8') !== '1.24\n') fail();
  if (!(await readFile(path.join(directory, 'THIRD_PARTY_NOTICES.md'))).equals(await readFile(path.join(directory, 'runtime/notices/THIRD_PARTY_NOTICES.md')))) fail();
}

export function verifyImageArtifacts(repository, version, assets) {
  if (repository !== 'attsontools/atimage' || typeof version !== 'string' || version.length > 128 || !/^[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/.test(version) || !Array.isArray(assets) || assets.length !== 5) fail();
  const seen = new Set();
  for (const asset of assets) {
    const target = `${asset.os}/${asset.arch}`;
    const fileName = `AT.Image_${version}_${asset.os}_${asset.arch}.atpkg`;
    if (!Object.values(policy.targets).some(value => value.os === asset.os && value.arch === asset.arch)
      || seen.has(target) || asset.fileName !== fileName
      || asset.url !== `https://github.com/${repository}/releases/download/v${version}/${fileName}`
      || !Number.isSafeInteger(asset.size) || asset.size < 1 || asset.size > 1024 * 1024 * 1024
      || typeof asset.sha256 !== 'string' || !/^[0-9a-f]{64}$/.test(asset.sha256)) fail();
    seen.add(target);
  }
}

export function verifyImageBinary(bytes, os, arch) {
  let valid = false;
  if (os === 'macos' && bytes.length >= 32 && ['aarch64', 'x86_64'].includes(arch)) {
    valid = bytes.readUInt32LE(0) === 0xfeedfacf && bytes.readUInt32LE(4) === (arch === 'aarch64' ? 0x100000c : 0x1000007);
  }
  if (os === 'linux' && bytes.length >= 64 && ['aarch64', 'x86_64'].includes(arch)) {
    valid = bytes.subarray(0, 4).equals(Buffer.from([0x7f, 0x45, 0x4c, 0x46])) && bytes[4] === 2 && bytes[5] === 1 && bytes.readUInt16LE(18) === (arch === 'aarch64' ? 183 : 62);
  }
  if (os === 'windows' && arch === 'x86_64' && bytes.length >= 64 && bytes.toString('ascii', 0, 2) === 'MZ') {
    const pe = bytes.readUInt32LE(0x3c);
    valid = pe + 24 <= bytes.length && bytes.readUInt32LE(pe) === 0x4550 && bytes.readUInt16LE(pe + 4) === 0x8664;
  }
  if (!valid) fail();
}
