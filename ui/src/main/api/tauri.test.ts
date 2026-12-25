import { beforeEach, describe, expect, it, vi } from 'vitest';

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke }));
const { drops, heard } = vi.hoisted(() => ({ drops: [] as Array<(e: unknown) => void>, heard: new Map<string, () => void>() }));
vi.mock('@tauri-apps/api/webview', () => ({ getCurrentWebview: () => ({ onDragDropEvent: async (cb: (e: unknown) => void) => { drops.push(cb); return () => {}; } }) }));
vi.mock('@tauri-apps/api/event', () => ({ listen: async (name: string, cb: () => void) => { heard.set(name, cb); return () => {}; }, emit: async () => {} }));

import { TauriBackend } from './tauri';

const answer = (by: Record<string, (args: never) => unknown>) =>
  invoke.mockImplementation(async (cmd: string, args: never) => by[cmd]!(args));

beforeEach(() => { invoke.mockReset(); });

describe('the key check', () => {
  it('tests the provider of the card and tells a tested key from a saved one', async () => {
    answer({ llm_key_test: (a: { providerId: string }) => (a.providerId === 'deepseek' ? 'works' : 'saved'), secret_status: () => true });
    expect(await new TauriBackend().secretCheck('deepseek')).toEqual({ ok: true, check: 'works' });
    expect(await new TauriBackend().secretCheck('stt-cloud')).toEqual({ ok: true, check: 'saved' });
    expect(invoke).toHaveBeenCalledWith('llm_key_test', { providerId: 'deepseek' });
  });
});

describe('picked files', () => {
  it('carry their real size, so a large one can be warned about', async () => {
    answer({ 'plugin:dialog|open': () => ['/x/big.pdf'], file_sizes: () => [70_000_000] });
    expect(await new TauriBackend().pickDocuments()).toEqual([{ path: '/x/big.pdf', name: 'big.pdf', size_bytes: 70_000_000 }]);
  });
});

describe('dropped files', () => {
  it('carry their real size too', async () => {
    answer({ file_sizes: () => [70_000_000] });
    const got = vi.fn();
    new TauriBackend().onFileDrop(got);
    await vi.waitFor(() => expect(drops).toHaveLength(1));
    drops[0]!({ payload: { type: 'drop', paths: ['/x/big.pdf'] } });
    await vi.waitFor(() => expect(got).toHaveBeenCalledWith([{ path: '/x/big.pdf', name: 'big.pdf', size_bytes: 70_000_000 }]));
  });
});

describe('a request to open something', () => {
  it('is heard for sources and for settings', async () => {
    const cb = vi.fn();
    await new TauriBackend().onNav(cb);
    heard.get('nav://source')!();
    heard.get('nav://settings')!();
    expect(cb).toHaveBeenCalledTimes(2);
  });
});

describe('a folder card', () => {
  it('is unreadable only when the core says it is not there', async () => {
    answer({ folder_get: () => Promise.reject({ code: 'not_found', params: {} }) });
    expect(await new TauriBackend().folderCardUnreadable('01JC8Z3K6Q9X2M4N7R5T0V0001')).toBe(true);
    answer({ folder_get: () => Promise.reject({ code: 'io', params: {} }) });
    expect(await new TauriBackend().folderCardUnreadable('01JC8Z3K6Q9X2M4N7R5T0V0001')).toBe(false);
  });
});
