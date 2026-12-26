import { describe, expect, it, vi } from 'vitest';
import { api } from './api';
import { stealth, stealthLevel } from './stealth.svelte';

const ok = { overlay_hidden: true, pixels_checked: true, main_visible: false, details: '' };

describe('stealthLevel', () => {
  it('is safe only when the OS flag is verified and the screen-grab (if it ran) did not see the overlay', () => {
    expect(stealthLevel({ state: 'verified' })).toBe('safe');
    expect(stealthLevel({ state: 'verified' }, ok)).toBe('safe');
  });
  it('is risk when the flag is degraded, unavailable, unknown, or the screen-grab saw the overlay', () => {
    expect(stealthLevel({ state: 'degraded', reason: 'x' })).toBe('risk');
    expect(stealthLevel({ state: 'unavailable', reason: 'x' })).toBe('risk');
    expect(stealthLevel(null)).toBe('risk');
    expect(stealthLevel({ state: 'verified' }, { ...ok, overlay_hidden: false })).toBe('risk');
  });
});

describe('a main window that was refused and is hidden now', () => {
  it('leaves the badge when the status event arrives', async () => {
    vi.stubGlobal('window', new EventTarget());
    let emit = (_: Parameters<Parameters<typeof api.onStealthStatus>[0]>[0]): void => {};
    vi.spyOn(api, 'onStealthStatus').mockImplementation((cb) => { emit = cb; return () => {}; });
    const refused = vi.spyOn(api, 'stealthMainRefused').mockResolvedValue(true);
    const stop = stealth.start();
    await vi.waitFor(() => expect(stealth.mainRefused).toBe(true));
    refused.mockResolvedValue(false);
    emit({ state: 'verified' });
    await vi.waitFor(() => expect(stealth.level).toBe('safe'));
    stop();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });
});
