import { existsSync, readFileSync, readdirSync } from 'node:fs';
import path from 'node:path';
import { describe, expect, it } from 'vitest';
import { builtinTools } from '../../src/builtinTools';

const retiredFrontendPaths = [
  'src/components/image/AnnotatePane.vue',
  'src/components/image/CaptureOverlay.vue',
  'src/components/image/CapturePane.vue',
  'src/components/image/CapturePinWindow.vue',
  'src/components/image/CompressPane.vue',
  'src/components/image/ConvertPane.vue',
  'src/components/image/ExifPane.vue',
  'src/components/image/ImageTool.vue',
  'src/components/image/OcrPane.vue',
  'src/components/image/captureOcr.test.ts',
  'src/components/image/captureOcr.ts',
  'src/components/image/captureRegion.test.ts',
  'src/components/image/captureRegion.ts',
  'src/components/image/imageBus.test.ts',
  'src/components/image/imageBus.ts',
  'src/components/image/shortcut.ts',
  'src/components/recording/RecordingTool.vue',
  'src/components/recording/captureRecording.test.ts',
  'src/components/recording/captureRecording.ts',
  'src/components/recording/recording.test.ts',
  'src/components/recording/recording.ts',
  'src/components/shell/ShortcutErrorNotifier.vue'
];

const retiredCommands = [
  'capture_screen', 'compress_images', 'convert_images', 'read_image_exif', 'strip_image_exif', 'ocr_image',
  'get_capture_shortcut', 'set_capture_shortcut', 'get_shortcut_register_errors',
  'open_capture_overlay', 'close_capture_overlay', 'ocr_capture_overlay', 'commit_capture_overlay',
  'pin_capture_overlay', 'copy_pin_image', 'copy_pin_to', 'set_capture_overlay_input_region',
  'mark_capture_overlay_ready', 'get_recording_shortcut', 'set_recording_shortcut',
  'get_native_recording_capabilities', 'prepare_native_recording', 'start_native_recording',
  'pause_native_recording', 'resume_native_recording', 'stop_native_recording', 'cancel_native_recording',
  'begin_recording_file', 'append_recording_chunk', 'finish_recording_file', 'cancel_recording_file',
  'recording_preview_url', 'present_recording_result', 'default_recording_path', 'save_recording_file',
  'discard_recording_file', 'open_recording_folder'
];

function productionFrontend() {
  return readdirSync('src', { recursive: true })
    .filter((entry) => /\.(?:vue|ts|css)$/.test(entry) && !entry.endsWith('.test.ts'))
    .map((entry) => [entry, readFileSync(path.join('src', entry), 'utf8')]);
}

describe('final platform-only shell', () => {
  it('contains only application management and generic platform routes and commands', () => {
    expect(builtinTools.map((tool) => tool.id)).toEqual(['app-management']);
    const app = readFileSync('src/App.vue', 'utf8');
    for (const match of app.matchAll(/from ['"]\.\/components\/([^'"]+)['"]/g)) {
      expect(match[1]).toMatch(/^(?:shell|plugins)\//);
    }
    expect([...app.matchAll(/import\(['"]\.\/components\/([^'"]+)['"]\)/g)].map((match) => match[1]).sort())
      .toEqual(['plugins/ApplicationManager.vue', 'plugins/PluginAuxiliaryWindow.vue', 'plugins/PluginFrame.vue']);
    expect([...app.matchAll(/selectedTool\.id\s*===\s*['"]([^'"]+)['"]/g)].map((match) => match[1]))
      .toEqual(['app-management']);
    const lib = readFileSync('src-tauri/src/lib.rs', 'utf8');
    expect([...lib.matchAll(/^mod (\w+);/gm)].map((match) => match[1]).sort())
      .toEqual(['capture_command', 'gpu_linux', 'plugin', 'service_takeover', 'updater']);
    const commands = lib.match(/tauri::generate_handler!\[([\s\S]*?)\]/)?.[1].split(',').map((value) => value.trim()).filter(Boolean);
    expect(commands?.length).toBeGreaterThan(0);
    for (const command of commands ?? []) {
      expect(command).toMatch(/^(?:open_external_url|plugin::(?:commands|shortcuts|auxiliary_window|http_service)::\w+|updater::commands::\w+)$/);
    }
  });

  it('contains no leftover business styles', () => {
    const tokens = readFileSync('src/styles/tokens.css', 'utf8');
    expect(tokens).not.toMatch(/--(?:canvas-bg|canvas-checker|shadow-canvas|purple|cyan)(?:-soft)?\s*:/);
  });

  it('contains no unused frontend shortcut dependency', () => {
    const packageJson = JSON.parse(readFileSync('package.json', 'utf8'));
    expect(packageJson.dependencies).not.toHaveProperty('@tauri-apps/plugin-global-shortcut');
  });

  it('keeps Host source free of every former business component and runtime owner', () => {
    for (const directory of ['ai', 'aria2', 'clipboard', 'codec', 'douyin', 'ecommerce', 'generator', 'http', 'image', 'json', 'network', 'recording', 'text', 'time']) {
      const root = `src/components/${directory}`;
      expect(existsSync(root) ? readdirSync(root, { recursive: true, withFileTypes: true }).filter((entry) => !entry.isDirectory()) : [], directory).toEqual([]);
    }
    for (const [file, source] of productionFrontend()) {
      expect(source, file).not.toMatch(/(?:class|function)\s+(?:ImageTool|RecordingTool|AiChatTool|TemplateTool)|getDisplayMedia|new MediaRecorder/);
    }
  });

  it.runIf(process.env.ATTOOL_SHELL_DIST_ROOT && process.env.ATTOOL_SHELL_BUNDLE_ROOT)('audits built frontend and native bundle for business runtime payloads', () => {
    const dist = process.env.ATTOOL_SHELL_DIST_ROOT;
    const bundle = process.env.ATTOOL_SHELL_BUNDLE_ROOT;
    expect(existsSync(path.join(dist, 'index.html'))).toBe(true);
    const bundleFiles = readdirSync(bundle, { recursive: true, withFileTypes: true }).filter((entry) => !entry.isDirectory()).map((entry) => path.relative(bundle, path.join(entry.parentPath, entry.name)));
    expect(bundleFiles.sort()).toEqual(['Contents/Info.plist', 'Contents/MacOS/attool', 'Contents/Resources/icon.icns', 'Contents/_CodeSignature/CodeResources']);
    const signatures = [...retiredCommands, 'capture-config.json', 'recording-config.json', 'attool-capture-', 'attool-recording-', 'TESSDATA_PREFIX', 'GST_PLUGIN_SYSTEM_PATH_1_0', 'getDisplayMedia', 'MediaRecorder'];
    for (const root of [dist, bundle]) {
      for (const entry of readdirSync(root, { recursive: true, withFileTypes: true }).filter((item) => item.isFile())) {
        const file = path.join(entry.parentPath, entry.name);
        const bytes = readFileSync(file);
        for (const signature of signatures) expect(bytes.includes(Buffer.from(signature)), `${file}: ${signature}`).toBe(false);
      }
    }
  });
});

describe('retired built-in Image frontend contract', () => {
  it.each(retiredFrontendPaths)('removes %s', (file) => {
    expect(existsSync(file), file).toBe(false);
  });

  it('keeps no built-in Image or Recording imports, routes, registration, or fixed window roots', () => {
    expect(existsSync('src/components/image')).toBe(false);
    expect(existsSync('src/components/recording')).toBe(false);
    for (const [file, source] of productionFrontend()) {
      for (const retired of ['ImageTool', 'RecordingTool', 'CaptureOverlay', 'CapturePinWindow', 'imageBus', 'components/image/', 'components/recording/']) {
        expect(source, `${file}: ${retired}`).not.toContain(retired);
      }
    }
    const app = readFileSync('src/App.vue', 'utf8');
    expect(app).not.toMatch(/selectedTool\.id\s*===\s*['"](?:image|recording)['"]/);
    expect(app).not.toMatch(/\.label\s*===\s*['"]capture-overlay['"]|\.label\.startsWith\(['"]capture-pin-/);
    expect(readFileSync('src/builtinTools.ts', 'utf8')).not.toMatch(/id:\s*['"](?:image|recording)['"]/);
  });

  it('keeps no legacy image events, coordinator, command strings, or browser recording flow', () => {
    for (const [file, source] of productionFrontend()) {
      for (const retired of ['recording://completed', 'recording://native-error', 'capture-failed', 'capture-overlay-init', 'capture-overlay-recording-toggle', 'MediaRecorder', 'getDisplayMedia', ...retiredCommands]) {
        expect(source, `${file}: ${retired}`).not.toContain(retired);
      }
    }
  });

  it('stops registering built-in capture and recording shortcuts at startup', () => {
    const lib = readFileSync('src-tauri/src/lib.rs', 'utf8');
    expect(lib).not.toContain('imaging::capture::register_capture_shortcut(app.handle())');
    expect(lib).not.toContain('recording::register_recording_shortcut(app.handle())');
  });

  it('preserves generic auxiliary windows, resources, shortcuts, and the external Image gateway', () => {
    const app = readFileSync('src/App.vue', 'utf8');
    const host = readFileSync('src/components/plugins/pluginHost.ts', 'utf8');
    const lib = readFileSync('src-tauri/src/lib.rs', 'utf8');
    expect(app).toContain('<PluginAuxiliaryWindow');
    expect(app).toContain('<PluginFrame');
    expect(readFileSync('src/components/plugins/PluginFrame.vue', 'utf8')).toContain("invoke('write_binary_file'");
    for (const method of ['host.image.process', 'host.image.capture', 'host.resources.resolve', 'host.shortcuts.getState']) {
      expect(host).toContain(`case '${method}'`);
    }
    expect(lib).toContain('tauri_plugin_global_shortcut::Builder::new()');
    expect(lib).toContain('plugin::shortcuts::ShortcutRuntime::default()');
    expect(readFileSync('src/components/shell/ToolIcon.vue', 'utf8')).toContain("name === 'image'");
    expect(readFileSync('src/types/tool.ts', 'utf8')).toContain("| 'edit'");
    expect(readFileSync('src/components/plugins/imageContract.ts', 'utf8')).toContain("'capture-overlay'");
  });
});

const retiredHostPaths = [
  'src-tauri/src/imaging', 'src-tauri/src/recording.rs', 'src-tauri/src/recording_preview.rs',
  'src-tauri/src/clipboard', 'src-tauri/vcpkg.json'
];

function productionHostRust() {
  return readdirSync('src-tauri/src', { recursive: true })
    .filter((entry) => entry.endsWith('.rs') && !entry.endsWith('_tests.rs'))
    .map((entry) => [entry, readFileSync(path.join('src-tauri/src', entry), 'utf8')]);
}

describe('retired Host Image runtime', () => {
  it.each(retiredHostPaths)('removes %s', (file) => {
    expect(existsSync(file), file).toBe(false);
  });

  it('contains no legacy commands, windows, events, capture state or history owner', () => {
    for (const [file, source] of productionHostRust()) {
      for (const retired of [...retiredCommands, 'crate::imaging', 'imaging::commands', 'RecordingStore',
        'ShortcutRegisterState', 'ShortcutRegisterErrors', 'recording_preview', 'recording://completed',
        'recording://native-error', 'capture-failed', 'capture-overlay-init', 'capture-overlay-recording-toggle',
        'capture-config.json', 'recording-config.json', 'attool-capture-', 'attool-recording-', 'attool-pin-',
        '.join("captures")', '.join("recordings")', '.join("pins")', 'xcap::', 'exif::', 'gstreamer::', 'gstreamer_app::']) {
        expect(source, `${file}: ${retired}`).not.toContain(retired);
      }
    }
  });

  it('keeps only generic external plugin window activation', () => {
    const source = readFileSync('src-tauri/src/capture_command.rs', 'utf8').split('#[cfg(test)]')[0];
    expect(source).toContain('--plugin-window');
    expect(source).toContain('open_external');
    expect(source).toContain('attool-commands.sock');
    for (const retired of ['--capture', '--recording', 'CommandRequest::Capture', 'CommandRequest::Recording', 'system_capture_command', 'system_recording_command']) {
      expect(source).not.toContain(retired);
    }
  });

  it('removes fixed capture windows, image clipboard scopes and capture-only dependencies', () => {
    const config = JSON.parse(readFileSync('src-tauri/tauri.conf.json', 'utf8'));
    const capabilities = JSON.parse(readFileSync('src-tauri/capabilities/default.json', 'utf8'));
    expect(config.app.windows.map((window) => window.label)).toEqual(['main']);
    expect(capabilities.windows).toEqual(['main', 'plugin-aux-*']);
    expect(capabilities.permissions).not.toContain('clipboard-manager:allow-read-image');
    expect(capabilities.permissions).not.toContain('clipboard-manager:allow-write-image');
    expect(capabilities.permissions).toContain('clipboard-manager:allow-write-text');
    expect(readFileSync('src-tauri/Cargo.toml', 'utf8')).not.toMatch(/^(?:kamadak-exif|xcap|core-graphics|core-foundation|gstreamer|gstreamer-app|wl-clipboard-rs)\s*=/m);
  });

  it('does not bundle Image runtimes or Template runtimes', () => {
    expect(JSON.parse(readFileSync('package.json', 'utf8')).dependencies).not.toHaveProperty('@tauri-apps/plugin-global-shortcut');
    for (const file of ['src-tauri/build.rs', 'src-tauri/tauri.conf.json', '.github/workflows/build.yml']) {
      const source = readFileSync(file, 'utf8');
      expect(source, file).not.toMatch(/tesseract|tessdata|gstreamer|vcpkg|libvpx|native-runtime-cache/i);
    }
    expect(readFileSync('src-tauri/Cargo.toml', 'utf8')).toMatch(/^image\s*=/m);
    expect(readFileSync('src-tauri/build.rs', 'utf8')).not.toContain('QUICKJS');
    expect(readFileSync('src-tauri/tauri.conf.json', 'utf8')).not.toContain('build:psd-sidecar');
  });

  it('preserves Image Host API, background service, generic overlays and file saves', () => {
    expect(readFileSync('src-tauri/src/lib.rs', 'utf8')).toContain('plugin::commands::write_binary_file');
    expect(readFileSync('src-tauri/src/lib.rs', 'utf8')).toContain('plugin::commands::open_system_shortcut_settings');
    expect(readFileSync('src-tauri/src/plugin/auxiliary_platform/linux.rs', 'utf8')).toContain('libgtk-layer-shell');
    expect(readFileSync('src-tauri/src/plugin/http_service.rs', 'utf8')).toContain('start_background_services');
    expect(readFileSync('src-tauri/src/plugin/package.rs', 'utf8')).toContain('runtime/tesseract/VERSION');
  });

  it.runIf(process.env.ATTOOL_IMAGE_DIST_ROOT)('audits built frontend for retired image entry points', () => {
    for (const entry of readdirSync(process.env.ATTOOL_IMAGE_DIST_ROOT, { recursive: true, withFileTypes: true }).filter((entry) => entry.isFile())) {
      const file = path.join(entry.parentPath, entry.name);
      const bytes = readFileSync(file);
      for (const signature of [...retiredCommands, 'ImageTool', 'CaptureOverlay', 'CapturePinWindow', 'getDisplayMedia', 'MediaRecorder']) {
        expect(bytes.includes(Buffer.from(signature)), `${file}: ${signature}`).toBe(false);
      }
    }
  });
});
