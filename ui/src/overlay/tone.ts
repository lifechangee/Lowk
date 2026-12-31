import type { Tone, ToneKind } from '../lib/ipc/bindings';

export interface ToneVars {
  rgb: string;
  fg: string;
  inv: string;
  int: string;
  mv: string;
  mrgb: string;
  smin: number;
  lines: string;
}

export const PRESETS: Record<ToneKind, ToneVars> = {
  dark: { rgb: '12,12,15', fg: '247,247,249', inv: '0,0,0', int: '94,224,138', mv: '255,194,74', mrgb: '26,26,31', smin: 0, lines: '--said:.5;--mark:.3;--recs:rgb(255,107,109)' },
  light: { rgb: '255,255,255', fg: '10,11,15', inv: '255,255,255', int: '0,113,49', mv: '130,91,0', mrgb: '237,237,238', smin: 0, lines: '--said:.54;--mark:.42;--recs:rgb(190,18,28)' },
  color: { rgb: '40,14,80', fg: '255,255,255', inv: '30,0,60', int: '90,255,150', mv: '255,214,102', mrgb: '53,28,90', smin: 0, lines: '--said:.56;--mark:.4;--recs:rgb(255,125,127)' },
};

export function normalizeRgb(s: string): string | null {
  const hex = /^#?([0-9a-f]{6})$/i.exec(s.trim());
  if (hex) {
    const n = parseInt(hex[1]!, 16);
    return `${(n >> 16) & 255},${(n >> 8) & 255},${n & 255}`;
  }
  const m = s.match(/\d+(\.\d+)?/g);
  if (!m || m.length < 3) return null;
  return m
    .slice(0, 3)
    .map((x) => Math.min(255, Math.max(0, Math.round(Number(x)))))
    .join(',');
}

function parts(rgb: string): number[] {
  return rgb.split(',').map(Number);
}

export function menuRgb(rgb: string, kind: ToneKind): string {
  const from = parts(PRESETS[kind].rgb);
  const to = parts(PRESETS[kind].mrgb);
  return parts(rgb).map((v, i) => Math.min(255, Math.max(0, v + to[i]! - from[i]!))).join(',');
}

export function toneToVars(t: Pick<Tone, 'tone' | 'rgb' | 'fg' | 'inv' | 'int' | 'mv'> & { scrim_min?: number | null }): ToneVars {
  const base = PRESETS[t.tone];
  const pick = (v: string, fb: string) => normalizeRgb(v) ?? fb;
  const rgb = pick(t.rgb, base.rgb);
  const fg = pick(t.fg, base.fg);
  return { rgb, fg, inv: pick(t.inv, base.inv), int: pick(t.int, base.int), mv: pick(t.mv, base.mv), mrgb: menuRgb(rgb, t.tone), smin: Math.min(0.95, Math.max(0, t.scrim_min ?? 0)), lines: base.lines };
}

export function density(transparency: number): number {
  const p = Math.min(90, Math.max(0, Number.isFinite(transparency) ? transparency : 25));
  return Math.round((1 - p / 200) * 1000) / 1000;
}

export interface ToneGrid {
  cols: number;
  rows: number;
  cells: Tone[];
}

export type ToneEvent = Tone & { grid?: ToneGrid | null };

export const GRID_COLS = 12;
export const GRID_ROWS = 8;
export const BAND_PX = 4;

export function parseGrid(t: ToneEvent): ToneVars[] | null {
  const g = t.grid;
  if (!g || g.cols !== GRID_COLS || g.rows !== GRID_ROWS || !Array.isArray(g.cells) || g.cells.length !== GRID_COLS * GRID_ROWS) return null;
  return g.cells.map((c) => toneToVars(c));
}

export function luma(rgb: string): number {
  const [r, g, b] = parts(rgb).map((v) => {
    const c = (v ?? 0) / 255;
    return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r! + 0.7152 * g! + 0.0722 * b!;
}

export interface BlockTone {
  fg: string;
  inv: string;
  rgb: string;
  int: string;
  mv: string;
  mixed: boolean;
}

export function blockTone(cells: ToneVars[], rect: { x0: number; y0: number; x1: number; y1: number }): BlockTone {
  const c0 = Math.min(GRID_COLS - 1, Math.max(0, Math.floor(rect.x0 * GRID_COLS)));
  const c1 = Math.min(GRID_COLS - 1, Math.max(c0, Math.ceil(rect.x1 * GRID_COLS - 1e-6) - 1));
  const r0 = Math.min(GRID_ROWS - 1, Math.max(0, Math.floor(rect.y0 * GRID_ROWS)));
  const r1 = Math.min(GRID_ROWS - 1, Math.max(r0, Math.ceil(rect.y1 * GRID_ROWS - 1e-6) - 1));
  const under: { v: ToneVars; area: number }[] = [];
  const ov = (a0: number, a1: number, b0: number, b1: number) => Math.max(0, Math.min(a1, b1) - Math.max(a0, b0));
  const total = Math.max(1e-9, (rect.x1 - rect.x0) * (rect.y1 - rect.y0));
  for (let r = r0; r <= r1; r++) {
    for (let c = c0; c <= c1; c++) {
      const area = rect.x1 > rect.x0 && rect.y1 > rect.y0 ? (ov(rect.x0, rect.x1, c / GRID_COLS, (c + 1) / GRID_COLS) * ov(rect.y0, rect.y1, r / GRID_ROWS, (r + 1) / GRID_ROWS)) / total : 1;
      under.push({ v: cells[r * GRID_COLS + c]!, area });
    }
  }
  const counted = under.filter((u) => u.area >= 0.1);
  const pool = counted.length ? counted : under;
  const groups = new Map<string, { area: number; rep: { v: ToneVars; area: number } }>();
  for (const u of pool) {
    const g = groups.get(u.v.fg) ?? { area: 0, rep: u };
    g.area += u.area;
    if (u.area > g.rep.area) g.rep = u;
    groups.set(u.v.fg, g);
  }
  let best = [...groups.values()][0]!;
  for (const g of groups.values()) {
    if (g.area > best.area + 1e-9 || (Math.abs(g.area - best.area) <= 1e-9 && luma(g.rep.v.rgb) < luma(best.rep.v.rgb))) best = g;
  }
  const l = under.filter((u) => u.area >= 0.02 || !counted.length).map((u) => luma(u.v.rgb));
  const v = best.rep.v;
  return { fg: v.fg, inv: v.inv, rgb: v.rgb, int: v.int, mv: v.mv, mixed: Math.max(...l) - Math.min(...l) > 0.3 };
}

export interface TextGradient {
  image: string;
  size: string;
  position: string;
}

export function textGradient(cells: ToneVars[], root: { w: number; h: number }, off: { x: number; y: number }, box?: { w: number; h: number }): TextGradient {
  const rowH = root.h / GRID_ROWS;
  const image: string[] = [];
  const size: string[] = [];
  const position: string[] = [];
  for (let r = 0; r < GRID_ROWS; r++) {
    if (box && ((r + 1) * rowH <= off.y - 1 || r * rowH >= off.y + box.h + 1)) continue;
    const stops = Array.from({ length: GRID_COLS }, (_, c) => `rgb(${cells[r * GRID_COLS + c]!.fg}) ${(c * 100) / GRID_COLS}% ${((c + 1) * 100) / GRID_COLS}%`);
    image.push(`linear-gradient(90deg, ${stops.join(', ')})`);
    size.push(`${root.w}px ${rowH}px`);
    position.push(`${-off.x}px ${r * rowH - off.y}px`);
  }
  if (!image.length) return textGradient(cells, root, off);
  return { image: image.join(', '), size: size.join(', '), position: position.join(', ') };
}

export function cellsToStyle(cells: ToneVars[]): string {
  return cells.map((c, i) => `--c${i}:rgb(${c.rgb})`).join(';');
}

export const FADE_S = 0.07;

export const SCRIM_TRANSITION = `${Array.from({ length: GRID_COLS * GRID_ROWS }, (_, i) => `--c${i} ${FADE_S}s`).join(',')},opacity ${FADE_S}s`;

export function scrimRowGradient(r: number): string {
  const edge = (k: number) => `calc(${k} * 100% / ${GRID_COLS}`;
  const stops: string[] = [];
  for (let c = 0; c < GRID_COLS; c++) {
    const v = `var(--c${r * GRID_COLS + c})`;
    const from = c === 0 ? '' : ` ${edge(c)} + var(--band))`;
    const to = c === GRID_COLS - 1 ? '' : ` ${edge(c + 1)} - var(--band))`;
    stops.push(`${v}${from}${to}`);
  }
  return `linear-gradient(90deg, ${stops.join(', ')})`;
}

export function scrimRowStyle(r: number): string {
  const top = r === 0 ? '' : `top:calc(${r} * 100% / ${GRID_ROWS} - var(--band));-webkit-mask-image:linear-gradient(180deg,transparent,#000 calc(2 * var(--band)));mask-image:linear-gradient(180deg,transparent,#000 calc(2 * var(--band)));`;
  return `${top}background:${scrimRowGradient(r)}`;
}

let registered = false;
export function registerCellProps(): void {
  if (registered || typeof CSS === 'undefined' || !('registerProperty' in CSS)) return;
  registered = true;
  for (let i = 0; i < GRID_COLS * GRID_ROWS; i++) {
    try {
      CSS.registerProperty({ name: `--c${i}`, syntax: '<color>', inherits: true, initialValue: '#0c0c0f' });
    } catch {
    }
  }
}

export function varsToStyle(v: ToneVars, transparency: number, fontPx: number): string {
  const lift = Math.round(Math.max(0, Math.min(90, transparency) - 25) * 3) / 1000;
  return `--rgb:${v.rgb};--fg:${v.fg};--inv:${v.inv};--int:${v.int};--mv:${v.mv};--mrgb:${v.mrgb};--smin:${v.smin};--floor:${density(transparency)};--tra:${lift};${v.lines};--ov-fs:${fontPx}px`;
}
