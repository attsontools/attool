import { describe, it, expect } from 'vitest';
import { builtinTools } from '../builtinTools';
import type { ToolGroup } from './tool';

const knownGroups: ToolGroup[] = ['download', 'edit', 'network', 'utility'];
const tools = builtinTools.filter((tool) => tool.source !== 'platform');

describe('Tool.group', () => {
  it('每个 tool 都在 4 个合法 group 之一', () => {
    for (const t of tools) {
      expect(knownGroups).toContain(t.group);
    }
  });

  it('只保留尚未退场的业务工具', () => {
    expect(tools.map((tool) => tool.id)).toEqual(['template', 'network', 'ai-chat']);
    expect(tools.some((tool) => tool.id === 'image')).toBe(false);
    expect(tools.some((tool) => tool.id === 'clipboard')).toBe(false);
    expect(tools.some((tool) => tool.id === 'codec')).toBe(false);
    expect(tools.some((tool) => tool.id === 'generator')).toBe(false);
    expect(tools.some((tool) => tool.id === 'json')).toBe(false);
    expect(tools.some((tool) => tool.id === 'text')).toBe(false);
    expect(tools.some((tool) => tool.id === 'time')).toBe(false);
    expect(tools.some((tool) => tool.id === 'http')).toBe(false);
  });
});
