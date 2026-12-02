import { existsSync, readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';

const retiredFrontendPaths = [
  'src/components/ecommerce/BatchTaskPanel.vue',
  'src/components/ecommerce/LayerProperties.vue',
  'src/components/ecommerce/LayerTree.vue',
  'src/components/ecommerce/TemplateCanvas.vue',
  'src/components/ecommerce/TemplateResourcePanel.vue',
  'src/components/ecommerce/TemplateTool.vue',
  'src/components/ecommerce/templateDefaults.ts',
  'src/types/ecommerceTemplate.ts',
  'src/utils/ecommerceTemplate.ts',
  'src/utils/ecommerceTemplate.test.ts',
  'src/styles/template-editor.css'
];

const retiredHostPaths = [
  'src-tauri/src/ecommerce/commands.rs',
  'src-tauri/src/ecommerce/mod.rs',
  'src-tauri/src/ecommerce/models.rs',
  'src-tauri/src/ecommerce/owner.rs',
  'src-tauri/src/ecommerce/psd_bridge.rs',
  'src-tauri/src/ecommerce/render.rs',
  'src-tauri/src/ecommerce/storage.rs',
  'src-tauri/tests/ecommerce_owner.rs',
  'src-tauri/tests/ecommerce_psd_bridge.rs',
  'src-tauri/tests/ecommerce_render.rs',
  'src-tauri/tests/ecommerce_storage.rs',
  'src-tauri/python/psd_template_bridge.py',
  'src-tauri/python/psd_template_bridge_test.py',
  'src-tauri/python/requirements-build.txt',
  '.github/scripts/build-psd-sidecar.mjs',
  '.github/scripts/psd-sidecar.test.mjs'
];

describe('retired built-in Template contract', () => {
  it('keeps no built-in Template frontend route or owned source files', () => {
    const app = readFileSync('src/App.vue', 'utf8');
    const main = readFileSync('src/main.ts', 'utf8');

    for (const retiredPath of retiredFrontendPaths) {
      expect(existsSync(retiredPath), retiredPath).toBe(false);
    }
    expect(app).not.toContain('TemplateTool');
    expect(app).not.toContain("selectedTool.id === 'template'");
    expect(main).not.toContain('template-editor.css');
  });

  it('preserves the Host API Template transport and picker boundary', () => {
    const host = readFileSync('src/components/plugins/pluginHost.ts', 'utf8');
    for (const method of [
      'template.templates.list',
      'template.templates.load',
      'template.templates.save',
      'template.templates.rename',
      'template.templates.delete',
      'template.psd.import',
      'template.assets.import',
      'template.assets.save',
      'template.assets.list',
      'template.assets.delete',
      'template.batch.sources.register',
      'template.batch.run',
      'template.batch.save',
      'template.settings.get',
      'template.settings.update'
    ]) expect(host).toContain(`'${method}'`);
    expect(host).toContain("case 'host.template.pickFiles'");
    expect(host).toContain("case 'host.template.pickDirectory'");
    expect(host).toContain("case 'host.template.project'");
    expect(host).toContain('resolveTemplateSelections');
    expect(host).toContain('consumeTemplateSelection');
  });

  it('keeps no Host-owned Template commands, database owner, renderer, or PSD runtime', () => {
    for (const retiredPath of retiredHostPaths) {
      expect(existsSync(retiredPath), retiredPath).toBe(false);
    }

    const rustEntry = readFileSync('src-tauri/src/lib.rs', 'utf8');
    for (const retiredSymbol of [
      'pub mod ecommerce',
      'EcommerceStore',
      'LegacyTemplateOwner',
      'import_psd_template',
      'list_ecommerce_templates',
      'run_batch_replace_tasks'
    ]) expect(rustEntry).not.toContain(retiredSymbol);

    const cargo = readFileSync('src-tauri/Cargo.toml', 'utf8');
    for (const retiredDependency of ['imageproc', 'fontdb', 'ab_glyph', 'fs2']) {
      expect(cargo).not.toMatch(new RegExp(`^${retiredDependency}\\s*=`, 'm'));
    }
    expect(cargo).toMatch(/^image\s*=/m);
    expect(cargo).toMatch(/^rusqlite\s*=/m);
  });

  it('does not build, bundle, update, or stage a Host PSD sidecar', () => {
    const packageJson = JSON.parse(readFileSync('package.json', 'utf8'));
    expect(packageJson.scripts['build:psd-sidecar']).toBeUndefined();

    const config = readFileSync('src-tauri/tauri.conf.json', 'utf8');
    const rustBuild = readFileSync('src-tauri/build.rs', 'utf8');
    const workflow = readFileSync('.github/workflows/build.yml', 'utf8');
    const stage = readFileSync('.github/scripts/stage-bundles.sh', 'utf8');
    const windows = readFileSync('src-tauri/src/updater/apply/windows.rs', 'utf8');
    const windowsScript = readFileSync('src-tauri/src/updater/scripts/update-windows.bat', 'utf8');
    const linuxScript = readFileSync('src-tauri/src/updater/scripts/install-linux.sh', 'utf8');
    for (const content of [config, rustBuild, workflow, windows, windowsScript, linuxScript]) {
      expect(content).not.toContain('psd-bridge');
      expect(content).not.toContain('PSD sidecar');
    }
    expect(stage).toContain('touch "$PACKAGE_DIR/sidecar/psd-bridge.exe"');
    expect(stage).not.toContain('cp "$SIDECAR');
    expect(config).not.toContain('build:psd-sidecar');
    expect(rustBuild).not.toContain('ATTOOL_PSD_BRIDGE_PATH');
    expect(workflow).not.toContain('src-tauri/python/requirements-build.txt');
  });
});
