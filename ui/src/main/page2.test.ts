import { describe, expect, it, vi } from 'vitest';
import { en, ru } from '../lib/i18n';
import { api } from './api';
import { session, ui } from './state.svelte';

vi.stubGlobal('location', { hash: '' });

describe('the waiting update', () => {
  it('does not promise a restart right after a recording when other work holds it', () => {
    for (const [dict, word] of [[en, /record/i], [ru, /запис/i]] as const) expect(dict['upd.restartWaiting']).not.toMatch(word);
  });
});

describe('J15 live line listeners over two calls', () => {
  it('are each freed', async () => {
    let open = 0;
    vi.spyOn(api, 'onLiveLine').mockImplementation(() => { open++; let off = false; return () => { if (!off) open--; off = true; }; });
    for (let i = 0; i < 2; i++) {
      await session.start(null, { kind: 'whole_system' }, 'System');
      expect(open).toBe(1);
      await session.stop();
      expect(open).toBe(0);
    }
  });
});

describe('the recording warning of a call', () => {
  it('does not outlive it', async () => {
    vi.spyOn(api, 'sessionStop').mockResolvedValue(undefined as never);
    await session.start(null, { kind: 'whole_system' }, 'System');
    session.systemIssue = 'failed';
    await session.stop();
    expect(session.systemIssue).toBeNull();
  });
});

describe('a stuck Stop', () => {
  it('is known to the session until the call ends', () => {
    const st = { call: 'c', demo: false, mic_on: true, mic_mode: 'on', mic_auto_unsupported: false } as const;
    session.sync({ ...st, phase: 'stopping', stuck: { lost_lines: false } });
    expect(session.stuck).toBe(true);
    session.sync({ ...st, phase: 'idle' });
    expect(session.stuck).toBe(false);
  });
});

describe('a lasting notice', () => {
  it('outlives its time and other notices until it is closed', () => {
    vi.useFakeTimers();
    ui.notify('lost', { label: 'Show', run: () => {}, dismissLabel: 'Close' }, 0);
    vi.advanceTimersByTime(3_600_000);
    expect(ui.toast).toBe('lost');
    ui.notify('saved');
    expect(ui.toast).toBe('saved');
    vi.advanceTimersByTime(5000);
    expect(ui.toast).toBe('lost');
    ui.closeToast();
    ui.notify('saved');
    vi.advanceTimersByTime(5000);
    expect(ui.toast).toBeNull();
    vi.useRealTimers();
  });
});
