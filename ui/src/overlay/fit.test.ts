import { describe, expect, it } from 'vitest';
import { panelHeight, type FitInput } from './fit';

const at = (o: Partial<FitInput>) => panelHeight({ rest: 180, text: 60, hasText: true, writing: false, grown: false, now: 0, font: 14, short: null, limit: 664, own: null, held: false, ...o });

describe('panel height', () => {
  it('fits the content between the minimum and the limit', () => {
    expect(at({ hasText: false, text: 0, rest: 150 }).height).toBe(172);
    expect(at({ text: 20 }).height).toBe(240);
    expect(at({ text: 200 }).height).toBe(382);
    expect(at({ text: 2000 }).height).toBe(664);
  });
  it('grows once while an answer is written, never line by line', () => {
    expect(at({ writing: true, text: 100 })).toEqual({ height: 320, grown: false });
    expect(at({ writing: true, text: 160 })).toEqual({ height: 664, grown: true });
    expect(at({ writing: true, grown: true, text: 170, now: 664 }).height).toBe(664);
    expect(at({ writing: true, text: 30, font: 18 }).height).toBe(368);
  });
  it('keeps a big window while the next short answer is written', () => {
    expect(at({ writing: true, text: 40, now: 600 })).toEqual({ height: 600, grown: false });
    expect(at({ text: 40, now: 600 }).height).toBe(240);
  });
  it('reading keeps six lines and code ten, never more than the text needs', () => {
    expect(at({ text: 400, short: 'reading' }).height).toBe(180 + 6 * 21 + 4);
    expect(at({ text: 400, short: 'code' }).height).toBe(180 + 10 * 20 + 4);
    expect(at({ text: 80, short: 'reading' }).height).toBe(262);
  });
  it('a size set by hand is the floor and holds for the answer it was set on', () => {
    expect(at({ own: 400, text: 20 }).height).toBe(400);
    expect(at({ own: 400, text: 400 }).height).toBe(582);
    expect(at({ own: 300, text: 400, held: true }).height).toBe(300);
    expect(at({ own: 200, text: 400, held: true }).height).toBe(180 + 3 * 21 + 4);
    expect(at({ own: 384, hasText: false, text: 0 }).height).toBe(384);
  });
});
