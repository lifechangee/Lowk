export const MIN_HEIGHT = 172;
export const GROW_MS = 180;
export const SHRINK_MS = 700;
export const PAINT_MS = 100;

export interface FitInput {
  rest: number;
  text: number;
  hasText: boolean;
  writing: boolean;
  grown: boolean;
  now: number;
  font: number;
  short: 'reading' | 'code' | null;
  limit: number;
  own: number | null;
  held: boolean;
}

export function panelHeight(i: FitInput): { height: number; grown: boolean } {
  const need = i.rest + i.text + 2;
  let grown = i.writing && i.grown;
  let height: number;
  if (i.writing) {
    const base = Math.min(i.limit, Math.max(320 + (i.font - 14) * 12, i.now));
    grown ||= need > base;
    height = grown ? i.limit : base;
  } else height = Math.min(i.limit, Math.max(i.hasText ? 240 : MIN_HEIGHT, need));
  if (i.short) height = Math.min(height, i.rest + (i.short === 'code' ? 10 * (i.font + 6) : 6 * (i.font + 7)) + 4);
  if (i.own !== null) {
    if (!i.hasText) height = Math.max(i.own, need);
    else height = Math.max(i.own, i.held ? i.rest + 3 * (i.font + 7) + 4 : height);
  }
  return { height: Math.round(height), grown };
}
