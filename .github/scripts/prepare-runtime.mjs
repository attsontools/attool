import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { chmodSync, copyFileSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';

const target = process.env.TAURI_ENV_TARGET_TRIPLE || process.argv.slice(2).find((argument) => argument !== '--');
if (!target) {
  console.error('TAURI_ENV_TARGET_TRIPLE or an explicit target triple is required');
  process.exit(1);
}

const manifest = JSON.parse(readFileSync('src-tauri/runtime-manifest.json', 'utf8'));
const windows = target.includes('windows');
const output = resolve('src-tauri/binaries/runtime', target);
rmSync(output, { recursive: true, force: true });
mkdirSync(resolve(output, 'quickjs/bin'), { recursive: true });

const quickJsAsset = manifest.quickJs.assets[target];
if (!quickJsAsset) throw new Error(`QuickJS does not support target ${target}`);
const quickJsBin = resolve(output, 'quickjs/bin', windows ? 'qjs.exe' : 'qjs');
const localQuickJs = process.env.ATTOOL_QUICKJS_PATH;
if (localQuickJs) {
  copyFileSync(resolve(localQuickJs), quickJsBin);
} else {
  const url = `https://github.com/quickjs-ng/quickjs/releases/download/v${manifest.quickJs.version}/${quickJsAsset.name}`;
  const response = await fetch(url);
  if (!response.ok) throw new Error(`download ${url}: HTTP ${response.status}`);
  const bytes = Buffer.from(await response.arrayBuffer());
  const actual = createHash('sha256').update(bytes).digest('hex');
  if (actual !== quickJsAsset.sha256) throw new Error(`QuickJS checksum mismatch: expected ${quickJsAsset.sha256}, got ${actual}`);
  writeFileSync(quickJsBin, bytes);
}
if (!windows) chmodSync(quickJsBin, 0o755);
const quickJsVersion = spawnSync(quickJsBin, ['--help'], { encoding: 'utf8' });
if (!`${quickJsVersion.stdout || ''}\n${quickJsVersion.stderr || ''}`.includes(`QuickJS-ng version ${manifest.quickJs.version}`)) {
  throw new Error(`QuickJS-ng ${manifest.quickJs.version} required`);
}
const quickJsSmoke = spawnSync(quickJsBin, ['-e', "console.log('ATTOOL_QJS_OK')"], { encoding: 'utf8' });
if (quickJsSmoke.status !== 0 || !quickJsSmoke.stdout.includes('ATTOOL_QJS_OK')) {
  throw new Error(`QuickJS-ng execution smoke test failed: ${quickJsSmoke.stderr || quickJsSmoke.stdout}`);
}
writeFileSync(resolve(output, 'quickjs/VERSION'), `${manifest.quickJs.version}\n`);

const notices = resolve(output, 'notices');
const licenses = resolve(notices, 'licenses');
mkdirSync(licenses, { recursive: true });
copyFileSync('src-tauri/THIRD_PARTY_NOTICES.md', resolve(notices, 'THIRD_PARTY_NOTICES.md'));
copyFileSync('src-tauri/licenses/yt-dlp-UNLICENSE.txt', resolve(licenses, 'yt-dlp-UNLICENSE.txt'));
copyFileSync('src-tauri/licenses/QuickJS-ng-MIT.txt', resolve(licenses, 'QuickJS-ng-MIT.txt'));
writeFileSync(resolve(notices, 'VERSION'), '2026-12-02\n');
writeFileSync(resolve(output, 'manifest.json'), `${JSON.stringify({ target, quickJs: manifest.quickJs.version }, null, 2)}\n`);
console.log(`Bundled runtime ready: ${output}`);
