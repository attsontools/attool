import { ref } from 'vue';
import type { KVStorage } from './useSidebarState';

const STORAGE_KEY = 'attool.lastTool';

const LEGACY_ID_MAP: Record<string, string> = {
  'ai-chat': 'plugin:com.attson.ai',
  template: 'plugin:com.attson.template',
  network: 'plugin:com.attson.network',
  douyin: 'plugin:com.attson.video',
  'video-link': 'plugin:com.attson.video',
  image: 'plugin:com.attson.image',
  recording: 'plugin:com.attson.image',
  codec: 'plugin:com.attson.codec',
  json: 'plugin:com.attson.json',
  time: 'plugin:com.attson.time',
  http: 'plugin:com.attson.http',
  aria2: 'plugin:com.attson.aria2'
};

export function useLastTool(storage: KVStorage = localStorage) {
  const stored = storage.getItem(STORAGE_KEY);
  const mapped = stored && !stored.startsWith('plugin:dev_') ? LEGACY_ID_MAP[stored] ?? stored : null;
  const lastToolId = ref<string | null>(mapped);

  function remember(id: string) {
    if (id.startsWith('plugin:dev_')) return;
    lastToolId.value = id;
    storage.setItem(STORAGE_KEY, id);
  }

  return { lastToolId, remember };
}
