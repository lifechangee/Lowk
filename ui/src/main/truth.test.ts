import { afterEach, describe, expect, it, vi } from 'vitest';
import { api, CommandError } from './api';
import { appErrorText } from './errors';
import { library, prefs, session, ui } from './state.svelte';

vi.stubGlobal('location', { hash: '' });

afterEach(async () => {
  vi.restoreAllMocks();
  await api.sessionStop();
  if (session.phase === 'recording') await session.stop();
  ui.toast = null;
  ui.toastAction = null;
});

const refused = (code: 'perm_microphone' | 'io' | 'invalid_argument') => new CommandError({ code, params: {} });

describe('J9 a call that did not start', () => {
  it('says why and offers to try again', async () => {
    vi.spyOn(api, 'sessionStart').mockRejectedValueOnce(refused('perm_microphone'));
    await session.start(null, { kind: 'whole_system' }, 'System', ['en'], 'listen');
    expect(session.phase).toBe('idle');
    expect(ui.toast).toBe(appErrorText({ code: 'perm_microphone', params: {} }));
    ui.toastAction!.run();
    await vi.waitFor(() => expect(session.phase).toBe('recording'));
    expect((globalThis as { __lowkStartOpts?: { scenario?: string } }).__lowkStartOpts?.scenario).toBe('listen');
  });
});

describe('J2 a refused settings change', () => {
  it('shows what is really saved and says so', async () => {
    await prefs.load();
    const before = prefs.value.audio?.keep_audio ?? false;
    vi.spyOn(api, 'settingsPatch').mockRejectedValueOnce(refused('io'));
    const ok = await prefs.patch({ audio: { keep_audio: !before } });
    expect(prefs.value.audio?.keep_audio ?? false).toBe(before);
    expect(ui.toast).toBe(appErrorText({ code: 'io', params: {} }));
    expect(ok).toBe(false);
  });
});
