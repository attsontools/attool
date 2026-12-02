import { existsSync, readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';

describe('application-owned runtime retirement', () => {
  it('removes host video runtimes and their preparation pipeline', () => {
    for (const file of [
      'src-tauri/runtime-manifest.json', 'src-tauri/src/bundled_tools.rs',
      'src-tauri/src/embedded_runtime.rs', '.github/scripts/prepare-runtime.mjs',
      '.github/scripts/smoke-runtime.mjs', '.github/scripts/install-yt-dlp.mjs',
      'src-tauri/licenses/QuickJS-ng-MIT.txt', 'src-tauri/licenses/yt-dlp-UNLICENSE.txt'
    ]) expect(existsSync(file), file).toBe(false);
    const config = JSON.parse(readFileSync('src-tauri/tauri.conf.json', 'utf8'));
    const pkg = JSON.parse(readFileSync('package.json', 'utf8'));
    expect(pkg.scripts).not.toHaveProperty('build:runtime');
    expect(config.build.beforeBuildCommand).not.toContain('build:runtime');
    for (const file of ['src-tauri/build.rs', '.github/workflows/build.yml', 'src-tauri/src/lib.rs']) {
      expect(readFileSync(file, 'utf8'), file).not.toMatch(/QUICKJS|bundled_tools|embedded_runtime|install-yt-dlp|build:runtime|smoke-runtime/);
    }
  });

  it('keeps package size budgets and generic Linux overlay libraries', () => {
    const size = readFileSync('.github/scripts/check-package-size.mjs', 'utf8');
    for (const budget of ['macos: 55', 'windows: 55', 'linux: 75']) expect(size).toContain(budget);
    expect(readFileSync('.github/scripts/stage-bundles.sh', 'utf8')).toContain('layer-shell');
  });
});
