import { expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { droppedPackage, previewDrop } from './packageDrop';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));

it('requires one non-empty package and transfers binary chunks before requesting a preview', async () => {
  const file = new File([new Uint8Array(2097153)], 'renamed.ATPKG');
  expect(() => droppedPackage([file, file])).toThrow('一个');
  expect(() => droppedPackage([new File(['abc'], 'x.atpkg.zip')])).toThrow('.atpkg');
  expect(() => droppedPackage([new File([], 'empty.atpkg')])).toThrow('空');
  const result = { kind: 'official', ticket: 'token' };
  vi.mocked(invoke).mockResolvedValueOnce(null).mockResolvedValueOnce(null).mockResolvedValueOnce(result);
  const progress = vi.fn();
  expect(await previewDrop(droppedPackage([file]), progress)).toEqual(result);
  expect(progress.mock.calls).toEqual([[2097152], [file.size]]);
  const calls = vi.mocked(invoke).mock.calls;
  expect(calls.map(c => c[0])).toEqual(['plugin_package_drop_chunk', 'plugin_package_drop_chunk', 'plugin_preview_package_drop']);
  const id = (calls[2]![1] as { id: string }).id;
  for (const [index, size] of [2097152, 1].entries()) {
    expect((calls[index]![1] as ArrayBuffer).byteLength).toBe(size);
    expect(calls[index]![2]?.headers).toEqual({ 'x-drop-id': id, 'x-drop-offset': String(index * 2097152) });
  }
});

it('releases the matching upload if a later chunk fails, without requesting confirmation', async () => {
  const send = vi.mocked(invoke);
  send.mockReset().mockResolvedValue(null).mockResolvedValueOnce(null).mockRejectedValueOnce(new Error('interrupted'));
  const file = new File([new Uint8Array(2097153)], 'app.atpkg');
  const progress = vi.fn();
  await expect(previewDrop(file, progress)).rejects.toThrow('interrupted');
  expect(progress.mock.calls).toEqual([[2097152]]);
  const id = new Headers(send.mock.calls[0]![2]?.headers).get('x-drop-id');
  expect(send).toHaveBeenLastCalledWith('plugin_cancel_package_drop', { id });
  expect(send).toHaveBeenCalledTimes(3);
});
