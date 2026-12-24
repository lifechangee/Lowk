import { afterEach, describe, expect, it, vi } from 'vitest';
import { en, ru } from '../lib/i18n';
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

describe('J15 the session event arrives before the start response', () => {
  it('listens once, keeps the lines and frees the listener on stop', async () => {
    const real = api.sessionStart.bind(api);
    const off = vi.fn();
    const listen = vi.spyOn(api, 'onLiveLine').mockImplementation(() => off);
    vi.spyOn(api, 'sessionStart').mockImplementation(async (o) => {
      const st = await real(o);
      session.sync(st);
      session.lines.push({ speaker: 'me', text: 'early', at_s: 0 });
      return st;
    });
    await session.start(null, { kind: 'whole_system' }, 'System');
    expect(listen).toHaveBeenCalledTimes(1);
    expect(session.sourceLabel).toBe('System');
    expect(session.lines.map((l) => l.text)).toEqual(['early']);
    await session.stop();
    expect(off).toHaveBeenCalledTimes(1);
  });
});

describe('J16 failures are shown', () => {
  it('a failed stop keeps the call on screen and says why', async () => {
    await session.start(null, { kind: 'whole_system' }, 'System');
    vi.spyOn(api, 'sessionStop').mockRejectedValueOnce(refused('io'));
    await session.stop().catch(() => undefined);
    expect(session.phase).toBe('recording');
    expect(ui.toast).toBe(appErrorText({ code: 'io', params: {} }));
  });
  it('does not claim idle before the core confirms', async () => {
    await session.start(null, { kind: 'whole_system' }, 'System');
    let confirm!: () => void;
    vi.spyOn(api, 'sessionStop').mockImplementationOnce(() => new Promise<void>((r) => (confirm = r)));
    const stopping = session.stop();
    expect(session.phase).toBe('recording');
    confirm();
    await stopping;
    expect(session.phase).toBe('idle');
  });
  it('a failed empty trash says why', async () => {
    vi.spyOn(api, 'trashEmpty').mockRejectedValueOnce(refused('io'));
    await library.emptyTrash();
    expect(ui.toast).toBe(appErrorText({ code: 'io', params: {} }));
  });
});

describe('H14 vault export', () => {
  it('says in its label that audio is left out', () => {
    expect(en['transfer.exportVault']).toMatch(/without audio/);
    expect(ru['transfer.exportVault']).toMatch(/без аудио/);
  });
});

describe('the mock core takes what the app sends', () => {
  it('saves a patch holding reactive proxies, as JSON would', async () => {
    const patch = { stt: { languages: new Proxy(['en'], {}) } };
    await expect(api.settingsPatch(patch)).resolves.toMatchObject({ stt: { languages: ['en'] } });
  });
});
