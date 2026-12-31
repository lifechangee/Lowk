import { afterEach, describe, expect, it, vi } from 'vitest';
import { api } from './api';
import { library, session } from './state.svelte';

vi.stubGlobal('location', { hash: '' });

afterEach(async () => { await api.sessionStop(); });

describe('Session.hydrate', () => {
  it('stays idle when no call is running', async () => {
    await session.hydrate();
    expect(session.phase).toBe('idle');
  });
  it('takes a running call: phase, call id, folder and the real start time', async () => {
    const st = await api.sessionStart({ title: null, folder: null, system: null, mic: null, demo: false, languages: null });
    await library.reload();
    expect(session.phase).toBe('idle');
    await session.hydrate();
    expect(session.phase).toBe('recording');
    expect(session.callId).toBe(st.call);
    const started = Date.parse(library.call(st.call!)!.started);
    expect(session.startedAt).toBe(started);
    expect(session.folder).toBe('sys:unsorted');
  });
});

describe('paused recording', () => {
  it('is marked as paused until it resumes', async () => {
    const running = await api.sessionStart({ title: null, folder: null, system: null, mic: null, demo: false, languages: null });
    session.sync({ ...running, phase: 'paused' });
    expect([session.phase, session.paused]).toEqual(['recording', true]);
    session.sync(running);
    expect(session.paused).toBe(false);
    session.sync({ ...running, phase: 'idle', call: null });
  });
});

describe('forgotten recording', () => {
  it('mirrors the lost app while recording and keeps the auto-stop message until the next call', async () => {
    const running = await api.sessionStart({ title: null, folder: null, system: null, mic: null, demo: false, languages: null });
    session.sync({ ...running, audio_lost: true, cloud_cut: true });
    expect(session.cloudCut).toBe(true);
    expect(session.audioLost).toBe(true);
    session.sync({ ...running, phase: 'idle', call: null, audio_lost: false, auto_stop: 'saved' });
    expect([session.phase, session.audioLost, session.autoStop]).toEqual(['idle', false, 'saved']);
    session.sync(running);
    expect(session.autoStop).toBeNull();
    session.sync({ ...running, phase: 'idle', call: null });
  });
});
