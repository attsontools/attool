import { existsSync, readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';

const manifestPath = 'src-tauri/runtime-manifest.json';

describe('bundled runtime manifest', () => {
  it('pins the remaining Video runtime sources', () => {
    expect(existsSync(manifestPath)).toBe(true);
    const manifest = JSON.parse(readFileSync(manifestPath, 'utf8'));

    expect(manifest).not.toHaveProperty('tesseract');
    expect(manifest).not.toHaveProperty('tessdata');
    expect(manifest).not.toHaveProperty('gstreamer');
    expect(manifest).not.toHaveProperty('aria2');
    expect(manifest.ytDlp.version).toMatch(/^\d{4}\.\d{2}\.\d{2}$/);
    expect(manifest.ytDlp.ejs.sha256).toMatch(/^[0-9a-f]{64}$/);
    expect(manifest.ytDlp.wheelSha256).toMatch(/^[0-9a-f]{64}$/);
    expect(manifest.ytDlp.ejs.wheelSha256).toMatch(/^[0-9a-f]{64}$/);
    expect(Object.keys(manifest.quickJs.assets)).toHaveLength(5);
    for (const asset of Object.values(manifest.quickJs.assets)) expect(asset.sha256).toMatch(/^[0-9a-f]{64}$/);
  });

  it('runs runtime preparation before every release build', () => {
    const packageJson = JSON.parse(readFileSync('package.json', 'utf8'));
    const tauriConfig = JSON.parse(readFileSync('src-tauri/tauri.conf.json', 'utf8'));
    const prepareRuntime = readFileSync('.github/scripts/prepare-runtime.mjs', 'utf8');

    expect(packageJson.scripts['build:runtime']).toBeTruthy();
    expect(tauriConfig.build.beforeBuildCommand).toContain('pnpm build:runtime');
    expect(prepareRuntime).toContain("process.argv.slice(2).find((argument) => argument !== '--')");
  });

  it('embeds prepared runtime files into the release executable', () => {
    const rustBuild = readFileSync('src-tauri/build.rs', 'utf8');
    const runtimeModule = readFileSync('src-tauri/src/bundled_tools.rs', 'utf8');

    expect(rustBuild).toContain('bundled_tools.rs');
    expect(rustBuild).toContain('EmbeddedFile');
    expect(rustBuild).not.toContain('"ARIA2"');
    expect(runtimeModule).toContain('include!(concat!(env!("OUT_DIR"), "/bundled_tools.rs"))');
    expect(runtimeModule).not.toContain('pub fn aria2');
  });

  it('verifies the pinned yt-dlp source before installing the shared runtime', () => {
    const workflow = readFileSync('.github/workflows/build.yml', 'utf8');
    const installer = readFileSync('.github/scripts/install-yt-dlp.mjs', 'utf8');

    expect(workflow).toContain('install-yt-dlp.mjs');
    expect(installer).toContain('manifest.ytDlp.sha256');
    expect(installer).toContain('manifest.ytDlp.ejs.sha256');
    expect(installer).toContain("createHash('sha256')");
  });

  it('allows smoke checks that only require a successful exit status', () => {
    const smokeRuntime = readFileSync('.github/scripts/smoke-runtime.mjs', 'utf8');

    expect(smokeRuntime).toContain('expected !== undefined && !output.includes(expected)');
  });

  it('ships third-party notices and size budgets without an aria2 source asset', () => {
    const workflow = readFileSync('.github/workflows/build.yml', 'utf8');
    const prepareRuntime = readFileSync('.github/scripts/prepare-runtime.mjs', 'utf8');
    const sizeCheck = readFileSync('.github/scripts/check-package-size.mjs', 'utf8');
    const notices = readFileSync('src-tauri/THIRD_PARTY_NOTICES.md', 'utf8');

    expect(prepareRuntime).toContain('THIRD_PARTY_NOTICES.md');
    expect(prepareRuntime).not.toContain("resolve(output, 'aria2");
    expect(workflow).not.toContain('aria2-1.37.0-source.tar.gz');
    expect(workflow).not.toContain('aria2.sourceSha256');
    expect(notices).not.toContain('| aria2 |');
    expect(sizeCheck).toContain("macos: 55");
    expect(sizeCheck).toContain("windows: 55");
    expect(sizeCheck).toContain("linux: 75");
  });
});
