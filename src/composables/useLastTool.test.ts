import { describe, it, expect } from 'vitest';
import { useLastTool } from './useLastTool';
import type { KVStorage } from './useSidebarState';

function fakeStorage(initial: Record<string, string> = {}) {
  const data = new Map(Object.entries(initial));
  const storage: KVStorage = {
    getItem: (k) => (data.has(k) ? data.get(k)! : null),
    setItem: (k, v) => { data.set(k, v); }
  };
  return { storage, data };
}

describe('useLastTool', () => {
  it('maps retired Template to the external application', () => {
    const { storage } = fakeStorage({ 'attool.lastTool': 'template' });
    expect(useLastTool(storage).lastToolId.value).toBe('plugin:com.attson.template');
  });
  it('maps retired AI to the external application', () => {
    const { storage } = fakeStorage({ 'attool.lastTool': 'ai-chat' });
    expect(useLastTool(storage).lastToolId.value).toBe('plugin:com.attson.ai');
  });
  it('maps retired network to the external application', () => {
    const { storage } = fakeStorage({ 'attool.lastTool': 'network' });
    expect(useLastTool(storage).lastToolId.value).toBe('plugin:com.attson.network');
  });
  it('returns null when no last tool stored', () => {
    const { storage } = fakeStorage();
    const { lastToolId } = useLastTool(storage);
    expect(lastToolId.value).toBeNull();
  });

  it('maps the removed aria2 tool to the external application', () => {
    const { storage } = fakeStorage({ 'attool.lastTool': 'aria2' });
    const { lastToolId } = useLastTool(storage);
    expect(lastToolId.value).toBe('plugin:com.attson.aria2');
  });

  it.each(['douyin', 'video-link'])('maps the removed %s tool to the external video application', (id) => {
    const { storage } = fakeStorage({ 'attool.lastTool': id });
    const { lastToolId } = useLastTool(storage);
    expect(lastToolId.value).toBe('plugin:com.attson.video');
  });

  it.each(['image', 'recording'])('maps the retired %s tool to the external Image application', (id) => {
    const { storage } = fakeStorage({ 'attool.lastTool': id });
    const { lastToolId } = useLastTool(storage);
    expect(lastToolId.value).toBe('plugin:com.attson.image');
  });

  it('maps the removed codec tool to the external application', () => {
    const { storage } = fakeStorage({ 'attool.lastTool': 'codec' });
    const { lastToolId } = useLastTool(storage);
    expect(lastToolId.value).toBe('plugin:com.attson.codec');
  });

  it('maps the removed time tool to the external application', () => {
    const { storage } = fakeStorage({ 'attool.lastTool': 'time' });
    const { lastToolId } = useLastTool(storage);
    expect(lastToolId.value).toBe('plugin:com.attson.time');
  });

  it('maps the removed JSON tool to the external application', () => {
    const { storage } = fakeStorage({ 'attool.lastTool': 'json' });
    const { lastToolId } = useLastTool(storage);
    expect(lastToolId.value).toBe('plugin:com.attson.json');
  });

  it('maps the removed HTTP tool to the external application', () => {
    const { storage } = fakeStorage({ 'attool.lastTool': 'http' });
    const { lastToolId } = useLastTool(storage);
    expect(lastToolId.value).toBe('plugin:com.attson.http');
  });

  it('remember persists tool id and updates state', () => {
    const { storage, data } = fakeStorage();
    const { lastToolId, remember } = useLastTool(storage);
    remember('template');
    expect(lastToolId.value).toBe('template');
    expect(data.get('attool.lastTool')).toBe('template');
  });
});

it('never starts a development service through session restoration', () => {
  const { storage } = fakeStorage();
  const key = `plugin:dev_${'a'.repeat(64)}_com.attson.image`;
  useLastTool(storage).remember(key);
  expect(useLastTool(storage).lastToolId.value).toBeNull();
  storage.setItem('attool.lastTool', key);
  expect(useLastTool(storage).lastToolId.value).toBeNull();
});
