import { describe, expect, it } from 'vitest';
import { saveText } from './util';

describe('J18 text typed while a save runs', () => {
  it('counts as saved only up to what was sent', async () => {
    let typed = 'first';
    let sent = '';
    const saved = await saveText(typed, async (t) => { sent = t; typed = 'first and more'; });
    expect(sent).toBe('first');
    expect(saved).toBe('first');
    expect(typed).not.toBe(saved);
  });
});
