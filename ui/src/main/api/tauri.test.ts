import { beforeEach, describe, expect, it, vi } from 'vitest';

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke }));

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
