import { existsSync, readFileSync, readdirSync } from 'node:fs';
import path from 'node:path';
import { describe, expect, it } from 'vitest';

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
  'compress_images', 'convert_images', 'read_image_exif', 'strip_image_exif', 'ocr_image',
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
