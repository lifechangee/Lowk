import { describe, expect, it } from 'vitest';
import { wheelToX } from './hscroll';

describe('wheelToX', () => {
  it('turns vertical wheel motion into sideways scrolling while the strip can move', () => {
    expect(wheelToX(0, 40, 0, 300)).toBe(40);
    expect(wheelToX(0, -40, 100, 300)).toBe(-40);
  });
  it('prefers the larger axis (trackpad swipes)', () => {
    expect(wheelToX(30, 5, 10, 300)).toBe(30);
  });
  it('passes the event on at the ends and when nothing overflows', () => {
    expect(wheelToX(0, -40, 0, 300)).toBe(0);
    expect(wheelToX(0, 40, 300, 300)).toBe(0);
    expect(wheelToX(0, 40, 0, 0)).toBe(0);
    expect(wheelToX(0, 0, 10, 300)).toBe(0);
  });
});
