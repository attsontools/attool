import { invoke } from '@tauri-apps/api/core';
import { acceptsExtension } from '../../composables/useFileDrop';
import type { DropPreview } from './types';

const CHUNK_BYTES = 2 * 1024 * 1024;

export function droppedPackage(files: ArrayLike<File>): File {
  const file = files[0];
  if (files.length !== 1 || !file || !acceptsExtension(file.name, ['atpkg'])) {
    throw new Error('请一次拖入一个 .atpkg 应用包');
  }
  if (!file.size) throw new Error('应用包为空，请检查文件');
  if (file.size > 256 * 1024 * 1024) throw new Error('拖入的应用包不能超过 256 MiB');
  return file;
}

export function cancelDrop(id: string) {
  return invoke<void>('plugin_cancel_package_drop', { id });
}

export async function previewDrop(file: File, onRead: (received: number) => void): Promise<DropPreview> {
  const id = Array.from(crypto.getRandomValues(new Uint8Array(16)), byte => byte.toString(16).padStart(2, '0')).join('');
  try {
    for (let offset = 0; offset < file.size; offset += CHUNK_BYTES) {
      const chunk = await file.slice(offset, offset + CHUNK_BYTES).arrayBuffer();
      const received = offset + chunk.byteLength;
      await invoke('plugin_package_drop_chunk', chunk, {
        headers: { 'x-drop-id': id, 'x-drop-offset': String(offset) }
      });
      onRead(received);
    }
    return await invoke<DropPreview>('plugin_preview_package_drop', { id, size: file.size });
  } catch (error) {
    await cancelDrop(id).catch(() => {});
    throw error;
  }
}
