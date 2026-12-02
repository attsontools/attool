import { existsSync, readFileSync, readdirSync } from 'node:fs';
import path from 'node:path';
import { describe, expect, it } from 'vitest';

const retiredFrontendPaths = [
  'src/components/ai/AiChatTool.vue',
  'src/components/ai/AiComposer.vue',
  'src/components/ai/AiMessageBubble.vue',
  'src/components/ai/AiMessageList.vue',
  'src/components/ai/AiModelPicker.vue',
  'src/components/ai/AiSessionList.vue',
  'src/components/ai/AiSettingsModal.vue',
  'src/components/ai/AiSystemPromptDrawer.vue',
  'src/components/ai/aiApi.ts',
  'src/components/ai/markdown.test.ts',
  'src/components/ai/markdown.ts',
  'src/components/ai/useAiChat.test.ts',
  'src/components/ai/useAiChat.ts',
  'src/types/ai.test.ts',
  'src/types/ai.ts'
];

const retiredHostPaths = [
  'src-tauri/src/ai/commands.rs',
  'src-tauri/src/ai/mod.rs',
  'src-tauri/src/ai/models.rs',
  'src-tauri/src/ai/providers/anthropic.rs',
  'src-tauri/src/ai/providers/mod.rs',
  'src-tauri/src/ai/providers/ollama.rs',
  'src-tauri/src/ai/providers/openai.rs',
  'src-tauri/src/ai/session.rs',
  'src-tauri/src/ai/storage.rs'
];

const retiredCommands = [
  'ai_list_providers',
  'ai_upsert_provider',
  'ai_delete_provider',
  'ai_list_models',
  'ai_upsert_model',
  'ai_delete_model',
  'ai_fetch_provider_models',
  'ai_list_sessions',
  'ai_create_session',
  'ai_get_session',
  'ai_update_session',
  'ai_delete_session',
  'ai_send',
  'ai_cancel',
  'ai_retry',
  'ai_export_session',
  'ai_export_config',
  'ai_import_config',
  'ai_save_attachment'
];

describe('retired built-in AI frontend contract', () => {
  it('keeps no built-in AI frontend files, route, or tool registration', () => {
    for (const path of retiredFrontendPaths) expect(existsSync(path), path).toBe(false);

    const app = readFileSync('src/App.vue', 'utf8');
    const builtins = readFileSync('src/builtinTools.ts', 'utf8');
    expect(app).not.toContain('AiChatTool');
    expect(app).not.toContain("selectedTool.id === 'ai-chat'");
    expect(builtins).not.toContain("id: 'ai-chat'");
  });

  it('preserves the external AI transport, Catalog identity, icon, and group', () => {
    const host = readFileSync('src/components/plugins/pluginHost.ts', 'utf8');
    const service = readFileSync('src-tauri/src/plugin/http_service.rs', 'utf8');
    const registry = readFileSync('.github/catalog/apps.json', 'utf8');
    const icons = readFileSync('src/components/shell/ToolIcon.vue', 'utf8');
    const toolTypes = readFileSync('src/types/tool.ts', 'utf8');

    expect(host).toContain("case 'host.ai.chat'");
    expect(host).toContain("'ai.messages.send'");
    expect(service).toContain('"ai.messages.send"');
    expect(registry).toContain('com.attson.ai');
    expect(registry).toContain('attsontools/atai');
    expect(registry).toContain('"icon": "chat"');
    expect(icons).toContain("name === 'chat'");
    expect(toolTypes).toContain("| 'utility'");
  });

  it('keeps no Host AI runtime, commands, events, or legacy data access', () => {
    for (const path of retiredHostPaths) expect(existsSync(path), path).toBe(false);

    const host = readFileSync('src-tauri/src/lib.rs', 'utf8');
    const service = readFileSync('src-tauri/src/plugin/http_service.rs', 'utf8');
    expect(service).toContain('#[cfg(all(test, unix))]\n#[path = "extracted_production_tests.rs"]');
    const rust = readdirSync('src-tauri/src', { recursive: true })
      .filter((entry) => entry.endsWith('.rs') && entry !== 'plugin/extracted_production_tests.rs')
      .map((entry) => readFileSync(path.join('src-tauri/src', entry), 'utf8'))
      .join('\n');
    expect(rust).not.toContain('pub mod ai');
    expect(rust).not.toContain('AiStore');
    expect(rust).not.toContain('AiSessionState');
    expect(rust).not.toContain('.join("ai")');
    expect(rust).not.toContain('ai-attachments');
    expect(rust).not.toContain('ai-chat-delta-');
    expect(rust).not.toContain('ai-chat-done-');
    for (const command of retiredCommands) expect(host, command).not.toContain(command);
  });
});
