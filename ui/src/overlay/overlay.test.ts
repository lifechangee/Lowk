import { readFileSync } from 'node:fs';
import { render } from 'svelte/server';
import { describe, expect, it, vi } from 'vitest';
import Answer from './Answer.svelte';
import { BAND_PX, GRID_COLS, GRID_ROWS, PRESETS, blockTone, scrimRowGradient, scrimRowStyle, textGradient, density, menuRgb, normalizeRgb, parseGrid, toneToVars, varsToStyle, type ToneEvent } from './tone';
import { OverlayStore, formatElapsed, splitBold } from './store.svelte';
import { ot, et } from './i18n';
import { plainAnswer } from './clipboard';
import { answerProblem, problems } from './problem';
import Header from './Header.svelte';
import Hints from './Hints.svelte';
import Subtitle from './Subtitle.svelte';
import type { OverlaySource } from './source';

describe('tone', () => {
  it('normalizes colour formats', () => {
    expect(normalizeRgb('#0c0c0f')).toBe('12,12,15');
    expect(normalizeRgb('rgb(12, 12, 15)')).toBe('12,12,15');
    expect(normalizeRgb('nope')).toBeNull();
  });
  it('falls back to the preset on bad input', () => {
    const v = toneToVars({ tone: 'dark', rgb: 'x', fg: 'y', inv: '', int: '', mv: '' });
    expect(v.rgb).toBe(PRESETS.dark.rgb);
  });
  it('every step of the transparency slider changes the density, up to 90%', () => {
    const steps = [0, 15, 25, 40, 60, 75, 90].map(density);
    expect(steps).toEqual([1, 0.925, 0.875, 0.8, 0.7, 0.625, 0.55]);
    expect(density(500)).toBe(0.55);
    expect(density(NaN)).toBe(0.875);
  });
  it('emits every input variable', () => {
    const s = varsToStyle({ ...PRESETS.light, mrgb: menuRgb(PRESETS.light.rgb, 'light') }, 40, 13);
    for (const v of ['--rgb', '--fg', '--inv', '--int', '--mv', '--mrgb', '--floor', '--said', '--mark']) expect(s).toContain(v + ':');
  });
});

describe('store', () => {
  it('renders the empty complement refusal in the answer overlay', () => {
    const s = new OverlayStore();
    s.applyLlm({ type: 'error', req_id: 'empty', error: { code: 'my_answer_empty', params: {}, detail: null } });
    const { body } = render(Answer, { props: { store: s } });
    expect(body).toContain('Сначала скажите ответ — дополнять пока нечего');
  });

  it('shows the empty complement refusal after an earlier answer, but ignores a stale error', () => {
    const s = new OverlayStore();
    s.applyLlm({ type: 'start', req_id: 'r1', qa_id: 'q1' });
    s.applyLlm({ type: 'delta', req_id: 'r1', seq: 0, text: 'ответ' });
    s.applyLlm({ type: 'done', req_id: 'r1', truncated: false, usage: null });
    s.applyLlm({ type: 'error', req_id: 'fresh', error: { code: 'my_answer_empty', params: {}, detail: null } });
    expect(s.errorCode).toBe('my_answer_empty');
    s.applyLlm({ type: 'start', req_id: 'r2', qa_id: 'q2' });
    s.applyLlm({ type: 'error', req_id: 'r1', error: { code: 'api_key_missing', params: {}, detail: null } });
    expect(s.errorCode).toBe(null);
    expect(s.streaming).toBe(true);
  });

  it('leaves the menu closed outside interactive mode', () => {
    const s = new OverlayStore();
    s.menuOpen = true;
    s.setMode('passive');
    expect(s.menuOpen).toBe(false);
  });
  it('formats time and bold', () => {
    expect(formatElapsed((47 * 60 + 12) * 1000)).toBe('00:47:12');
    expect(splitBold('a **b** c')).toEqual([{ text: 'a ', bold: false }, { text: 'b', bold: true }, { text: ' c', bold: false }]);
  });
  it('marks a cancelled partial answer while retaining its text', () => {
    const s = new OverlayStore();
    s.applyLlm({ type: 'start', req_id: 'r', qa_id: 'q' });
    s.applyLlm({ type: 'delta', req_id: 'r', text: 'Часть ответа' });
    s.applyLlm({ type: 'error', req_id: 'r', error: { code: 'llm_cancelled', params: {}, detail: null } });
    expect(s.streaming).toBe(false);
    expect(s.cancelled).toBe(true);
    expect(s.answer).toBe('Часть ответа');
    expect(s.answerError).toBe(false);
  });
  it('converts formatted answers to plain text for copying', () => {
    expect(plainAnswer('**Bold** and **strong**')).toBe('Bold and strong');
  });
});

describe('slow answer clock', () => {
  it('shows elapsed seconds after six seconds only until the first token', () => {
    vi.useFakeTimers();
    try {
      const s = new OverlayStore();
      s.applyLlm({ type: 'start', req_id: 'slow', qa_id: 'q' });
      vi.advanceTimersByTime(5_999);
      expect(s.slowSeconds).toBeLessThan(6);
      vi.advanceTimersByTime(1);
      expect(s.slowSeconds).toBe(6);
      vi.advanceTimersByTime(14_000);
      expect(s.slowSeconds).toBe(20);
      s.applyLlm({ type: 'delta', req_id: 'slow', text: 'first token' });
      vi.advanceTimersByTime(2_000);
      expect(s.slowSeconds).toBe(20);
      vi.useRealTimers();
    } finally {
      vi.useRealTimers();
    }
  });
});

describe('legibility', () => {
  it('passes the contrast floor of the backdrop through as --smin', () => {
    const v = toneToVars({ tone: 'light', rgb: '255,255,255', fg: '10,11,15', inv: '255,255,255', int: '14,130,62', mv: '166,96,0', scrim_min: 0.4 });
    expect(v.smin).toBe(0.4);
    expect(varsToStyle(v, 90, 13)).toContain('--smin:0.4');
  });
  it('keeps text opaque at 90% transparency', () => {
    const css = readFileSync(new URL('./overlay.css', import.meta.url), 'utf8');
    const m = /--tx: rgba\(var\(--fg\), calc\(([\d.]+) \+ var\(--k\) \* ([\d.]+)\)\)/.exec(css)!;
    expect(Number(m[1]) + 0.4 * Number(m[2])).toBeGreaterThanOrEqual(0.9);
  });
});

const toneOf = (k: 'dark' | 'light' | 'color') => ({ tone: k, rgb: PRESETS[k].rgb, fg: PRESETS[k].fg, inv: PRESETS[k].inv, int: PRESETS[k].int, mv: PRESETS[k].mv, luma: null, busy: null });

describe('the sketch values', () => {
  const screen = (tone: 'dark' | 'light' | 'color', rgb: string, fg: string) => varsToStyle(toneToVars({ tone, rgb, fg, inv: '', int: '', mv: '' }), 25, 14);
  it.each([
    ['dark', '12,12,15', '247,247,249', '--mrgb:26,26,31;', '--said:.5;--mark:.3;--recs:rgb(255,107,109)'],
    ['light', '255,255,255', '10,11,15', '--mrgb:237,237,238;', '--said:.54;--mark:.42;--recs:rgb(190,18,28)'],
    ['color', '40,14,80', '255,255,255', '--mrgb:53,28,90;', '--said:.56;--mark:.4;--recs:rgb(255,125,127)'],
  ] as const)('%s: menu background, said text, mark and record red', (tone, rgb, fg, menu, lines) => {
    const s = screen(tone, rgb, fg);
    expect(s).toContain(menu);
    expect(s).toContain(lines);
  });
  it('a tone read from the screen keeps the values of its theme and shifts the menu with the backdrop', () => {
    const s = screen('color', '1,14,66', '247,247,249');
    expect(s).toContain('--mrgb:14,28,76;');
    expect(s).toContain('--said:.56;');
    expect(screen('light', '8,8,8', '10,11,15')).toContain('--mrgb:0,0,0;');
  });
  it('writes Shift as ⇧ in the keys named in sentences', () => {
    const s = new OverlayStore();
    s.isMac = false;
    expect(render(Subtitle, { props: { store: s } }).body).toContain('Нажмите Ctrl+⇧+R, чтобы начать запись');
    s.phase = 'recording';
    expect(render(Answer, { props: { store: s, source: {} as OverlaySource } }).body).toContain('Ctrl+↵');
  });
  it('the overlay window keeps the default font smoothing, the main window stays antialiased', () => {
    const css = readFileSync(new URL('../lib/tokens.css', import.meta.url), 'utf8');
    expect(css).toMatch(/\nbody \{[^}]*-webkit-font-smoothing: antialiased;/);
    expect(css).toMatch(/\nbody\.overlay \{[^}]*-webkit-font-smoothing: auto;[^}]*\}\n:focus-visible/);
  });
  it('quiet text is 60%', () => {
    expect(readFileSync(new URL('./overlay.css', import.meta.url), 'utf8')).toContain('--quiet: rgba(var(--fg), calc(0.6 + var(--tra, 0)));');
  });
});

describe('live coding', () => {
  const start = (s: OverlayStore, req: string, template: string) => {
    s.applyLlm({ type: 'start', req_id: req, qa_id: 'q' });
    s.applyLlm({ type: 'meta', req_id: req, model: 'm', images: 0, template_id: template });
  };
  const html = (s: OverlayStore) => render(Answer, { props: { store: s, source } }).body;
  const seen = (s: OverlayStore) => html(s).replace(/<[^>]*>/g, '');
  it.each(['ru', 'en'] as const)('says the code is being thought about while it waits (%s)', (lang) => {
    const s = new OverlayStore();
    s.lang = lang;
    s.phase = 'recording';
    start(s, 'r1', 'livecode');
    const note = lang === 'ru' ? 'ИИ думает над кодом, 1 с' : 'AI is thinking about the code, 1 s';
    expect(seen(s)).toContain(note);
    expect(seen(s)).not.toContain(ot('overlay.answer.thinking', lang));
    s.backdateAsk(21_000);
    expect(seen(s)).not.toContain(ot('overlay.answer.slow', lang, { seconds: 21 }));
    expect(seen(s)).toContain(note.replace('1', '21'));
  });
  it('keeps the older answer on screen and drops the note with the next request', () => {
    const s = new OverlayStore();
    answered(s, 'r1', 'старый ответ');
    start(s, 'r2', 'livecode');
    expect(seen(s)).toContain('старый ответ');
    expect(seen(s)).toContain('ИИ думает над кодом');
    s.applyLlm({ type: 'start', req_id: 'r3', qa_id: 'q' });
    expect(seen(s)).not.toContain('ИИ думает над кодом');
  });
  const delta = (s: OverlayStore, text: string) => s.applyLlm({ type: 'delta', req_id: 'r1', text });
  const note = (n: number) => `ИИ думает над кодом, ${n} с`;
  const waiting = () => {
    vi.useFakeTimers();
    const s = new OverlayStore();
    start(s, 'r1', 'livecode');
    delta(s, 'Считаю по шагам.\n\n**Импорт**\n\n');
    return s;
  };
  it('stays with growing seconds under the spoken intro until the code starts', () => {
    try {
      const s = waiting();
      expect(seen(s)).toContain('Считаю по шагам.');
      expect(seen(s)).toContain(note(1));
      vi.advanceTimersByTime(3_000);
      expect(seen(s)).toContain(note(3));
      vi.advanceTimersByTime(5_000);
      expect(seen(s)).toContain(note(8));
      expect(seen(s)).not.toContain('дольше обычного');
      delta(s, '```py\n');
      expect(seen(s)).not.toContain('ИИ думает над кодом');
      expect(seen(s)).not.toContain('дольше обычного');
      expect(vi.getTimerCount()).toBe(0);
    } finally {
      vi.useRealTimers();
    }
  });
  it.each([
    ['done without code', (s: OverlayStore) => s.applyLlm({ type: 'done', req_id: 'r1', truncated: false, usage: null })],
    ['cancel', (s: OverlayStore) => failed(s, 'r1', 'llm_cancelled')],
    ['error', (s: OverlayStore) => failed(s, 'r1', 'llm_offline')],
    ['reset', (s: OverlayStore) => s.reset()],
  ] as const)('goes away with its timer on %s', (_, end) => {
    try {
      const s = waiting();
      expect(seen(s)).toContain(note(1));
      end(s);
      expect(seen(s)).not.toContain('ИИ думает над кодом');
      expect(s.streaming).toBe(false);
      expect(s.codeLine).toBeNull();
      expect(vi.getTimerCount()).toBe(0);
    } finally {
      vi.useRealTimers();
    }
  });
  it('keeps the changing seconds of both waiting lines out of the announcement', () => {
    const hidden = (words: string, tail: string) => new RegExp(`role="status"[^>]*>(?:<[^>]*>)*${words}(?:<!--[^>]*-->)*<span aria-hidden="true">(?:<!--[^>]*-->)*, ${tail}`);
    const code = new OverlayStore();
    start(code, 'r1', 'livecode');
    expect(html(code)).toMatch(hidden('ИИ думает над кодом', '1 с'));
    const usual = new OverlayStore();
    usual.phase = 'recording';
    start(usual, 'r1', 'brief');
    usual.backdateAsk(8_000);
    expect(html(usual)).toMatch(hidden('ИИ отвечает дольше обычного', '8 с'));
    answered(usual, 'r2', 'старый ответ');
    start(usual, 'r3', 'brief');
    usual.backdateAsk(8_000);
    expect(html(usual)).toMatch(hidden('ИИ отвечает дольше обычного', '8 с'));
  });
  const spoken = (text: string) => {
    const s = new OverlayStore();
    answered(s, 'r1', `${text}\n\n\`\`\`py\nimport os\n\`\`\``, 'livecode');
    return [...html(s).matchAll(/<div class="(?:p|li)\b[^"]*\bsay1\b[^>]*>(.*?)<\/div>/gs)].map((m) => m[1]!.replace(/<[^>]*>/g, '').trim());
  };
  it.each([
    ['intro and code', 'Считаю по шагам.', ['Считаю по шагам.']],
    ['two paragraphs and code', 'Первое.\n\nВторое.', ['Второе.']],
    ['two paragraphs, title and code', 'Первое.\n\nВторое.\n\n**Импорт**', ['Второе.']],
    ['title right after the intro', 'Считаю по шагам.\n**Импорт**', ['Считаю по шагам.']],
    ['no intro', '**Импорт**', []],
    ['code alone', '', []],
  ])('puts the 12 px mark after the spoken intro: %s', (_, text, want) => {
    expect(spoken(text)).toEqual(want);
  });
});

describe('adaptive grid (F5)', () => {
  const ev = (cells: ('dark' | 'light' | 'color')[]): ToneEvent => ({ ...toneOf('dark'), grid: { cols: GRID_COLS, rows: GRID_ROWS, cells: cells.map(toneOf) } });
  it('falls back to the global tone when the grid is absent or malformed', () => {
    expect(parseGrid(toneOf('dark'))).toBeNull();
    expect(parseGrid({ ...toneOf('dark'), grid: { cols: 2, rows: 2, cells: [] } })).toBeNull();
    const s = new OverlayStore();
    s.applyTone(toneOf('light'));
    expect(s.grid).toBeNull();
    expect(s.cells).toHaveLength(GRID_COLS * GRID_ROWS);
    expect(s.cells[7]!.rgb).toBe(PRESETS.light.rgb);
  });
  it('picks the text colour from the cells under each block', () => {
    const cells = Array.from({ length: GRID_COLS * GRID_ROWS }, (_, i) => (i % GRID_COLS < GRID_COLS / 2 ? 'dark' : 'light')) as ('dark' | 'light')[];
    const s = new OverlayStore();
    s.applyTone(ev(cells));
    expect(s.grid).toHaveLength(GRID_COLS * GRID_ROWS);
    const left = blockTone(s.grid!, { x0: 0, y0: 0, x1: 0.4, y1: 0.3 });
    const right = blockTone(s.grid!, { x0: 0.6, y0: 0, x1: 1, y1: 0.3 });
    const both = blockTone(s.grid!, { x0: 0, y0: 0, x1: 1, y1: 0.3 });
    expect(left.fg).toBe(PRESETS.dark.fg);
    expect(left.mixed).toBe(false);
    expect(right.fg).toBe(PRESETS.light.fg);
    expect(both.mixed).toBe(true);
  });
});

describe('sharp transitions (12x8)', () => {
  it('the scrim colour changes over a band of at most 10 px at every cell edge', () => {
    expect(2 * BAND_PX).toBeLessThanOrEqual(10);
    expect(2 * BAND_PX).toBeGreaterThanOrEqual(6);
    for (let r = 0; r < GRID_ROWS; r++) {
      const g = scrimRowGradient(r);
      const stops = [...g.matchAll(/var\(--c(\d+)\)((?: calc\([^)]*\)\))*)/g)];
      expect(stops).toHaveLength(GRID_COLS);
      stops.forEach((m, c) => {
        expect(Number(m[1])).toBe(r * GRID_COLS + c);
        const pos = [...m[2]!.matchAll(/calc\((\d+) \* 100% \/ 12 ([+-]) var\(--band\)\)/g)];
        expect(pos.map((p) => [Number(p[1]), p[2]])).toEqual([...(c === 0 ? [] : [[c, '+']]), ...(c === GRID_COLS - 1 ? [] : [[c + 1, '-']])]);
      });
    }
    expect(scrimRowStyle(3)).toContain('calc(2 * var(--band))');
    expect(scrimRowStyle(0)).not.toContain('mask');
  });
  it('text gradients are hard-stop and skip rows that do not touch the element', () => {
    const cells = Array.from({ length: GRID_COLS * GRID_ROWS }, (_, i) => toneToVars(toneOf(i % GRID_COLS < 6 ? 'dark' : 'light')));
    const g = textGradient(cells, { w: 600, h: 384 }, { x: 40, y: 60 }, { w: 300, h: 20 });
    const layers = g.image.split(/\), (?=linear-gradient)/);
    expect(layers.length).toBeLessThan(GRID_ROWS);
    for (const l of layers) {
      for (const m of l.matchAll(/(\d+(?:\.\d+)?)% (\d+(?:\.\d+)?)%/g)) expect(Number(m[2]) - Number(m[1])).toBeCloseTo(100 / GRID_COLS, 3);
    }
  });
  it('a block takes the cell it mostly sits on, never an average', () => {
    const cells = Array.from({ length: GRID_COLS * GRID_ROWS }, (_, i) => toneToVars(toneOf(i % GRID_COLS < 6 ? 'dark' : 'light')));
    const mostlyDark = blockTone(cells, { x0: 0.1, y0: 0.1, x1: 0.6, y1: 0.2 });
    expect(mostlyDark.fg).toBe(PRESETS.dark.fg);
    expect(mostlyDark.mixed).toBe(true);
    const mostlyLight = blockTone(cells, { x0: 0.4, y0: 0.1, x1: 0.9, y1: 0.2 });
    expect(mostlyLight.fg).toBe(PRESETS.light.fg);
  });
});

describe('streamed answer is applied once (F10)', () => {
  const start = { type: 'start', req_id: 'r1', qa_id: 'q' } as const;
  const delta = (text: string, seq?: number) => ({ type: 'delta', req_id: 'r1', text, seq }) as const;
  it('drops deltas repeated by seq and a repeated start', () => {
    const s = new OverlayStore();
    s.applyLlm(start);
    s.applyLlm(start);
    for (const [i, w] of ['Это ', 'подсказка-', 'заглушка'].entries()) {
      s.applyLlm(delta(w, i));
      s.applyLlm(delta(w, i));
    }
    s.applyLlm(start);
    expect(s.answer).toBe('Это подсказка-заглушка');
  });
  it('ignores deltas of another or finished request, and a second done', () => {
    const s = new OverlayStore();
    s.applyLlm(start);
    s.applyLlm(delta('a', 0));
    s.applyLlm({ type: 'delta', req_id: 'other', text: 'X' });
    s.applyLlm({ type: 'done', req_id: 'r1', truncated: false, usage: null });
    s.applyLlm(delta('b', 1));
    s.applyLlm({ type: 'done', req_id: 'r1', truncated: false, usage: null });
    expect(s.answer).toBe('a');
    expect(s.streaming).toBe(false);
  });
  it('a new request replaces the text', () => {
    const s = new OverlayStore();
    s.applyLlm(start);
    s.applyLlm(delta('a', 0));
    s.applyLlm({ type: 'start', req_id: 'r2', qa_id: 'q2' });
    s.applyLlm({ type: 'delta', req_id: 'r2', text: 'b', seq: 0 });
    expect(s.answer).toBe('b');
  });
});

describe('text size (F6)', () => {
  it('reaches the overlay root as --ov-fs', () => {
    expect(varsToStyle(PRESETS.dark, 40, 16)).toContain('--ov-fs:16px');
  });
});

const source = {} as OverlaySource;
const failed = (s: OverlayStore, req: string, code: string) => s.applyLlm({ type: 'error', req_id: req, error: { code, params: {}, detail: null } } as never);
const answered = (s: OverlayStore, req: string, text: string, template = 'brief') => {
  s.applyLlm({ type: 'start', req_id: req, qa_id: 'q' });
  s.applyLlm({ type: 'meta', req_id: req, model: 'm', images: 0, template_id: template });
  s.applyLlm({ type: 'delta', req_id: req, text });
  s.applyLlm({ type: 'done', req_id: req, truncated: false, usage: null });
};

describe('a problem never removes an answer', () => {
  it('keeps the old answer until the first new word and after a failure', () => {
    const s = new OverlayStore();
    answered(s, 'r1', 'старый ответ');
    s.applyLlm({ type: 'start', req_id: 'r2', qa_id: 'q' });
    expect([s.answer, s.waiting]).toEqual(['старый ответ', true]);
    failed(s, 'r2', 'network');
    expect(s.answer).toBe('старый ответ');
    expect(problems(s)).toMatchObject([{ id: 'answer', text: 'Нет интернета, новый ответ не пришёл', retry: true }]);
    const { body } = render(Hints, { props: { store: s, source } });
    expect(body).toContain('Повторить');
    s.applyLlm({ type: 'start', req_id: 'r3', qa_id: 'q' });
    expect(problems(s)).toEqual([]);
    s.applyLlm({ type: 'delta', req_id: 'r3', text: 'новый' });
    expect(s.answer).toBe('новый');
  });
  it('a rejected key is not called a missing one', () => {
    const s = new OverlayStore();
    s.phase = 'recording';
    s.applyLlm({ type: 'start', req_id: 'r', qa_id: 'q' });
    failed(s, 'r', 'api_key_rejected');
    expect(answerProblem(s)).toMatchObject({ text: 'Провайдер не принял ключ', settings: 'providers' });
  });
  it('without an answer the reason stands in its place with one button', () => {
    const s = new OverlayStore();
    s.phase = 'recording';
    s.applyLlm({ type: 'start', req_id: 'r', qa_id: 'q' });
    s.applyLlm({ type: 'error', req_id: 'r', error: { code: 'api_key_missing', params: { service: 'OpenRouter' }, detail: null } });
    expect(problems(s)).toEqual([]);
    expect(answerProblem(s)).toMatchObject({ text: 'Не задан ключ OpenRouter', settings: 'providers' });
    const { body } = render(Answer, { props: { store: s } });
    expect(body.match(/Не задан ключ/g)).toHaveLength(1);
    expect(body.match(/data-testid="open-settings"/g)).toHaveLength(1);
  });
  it('a cancel before the first word brings the old answer back', () => {
    const s = new OverlayStore();
    answered(s, 'r1', 'старый ответ');
    s.applyLlm({ type: 'start', req_id: 'r2', qa_id: 'q' });
    failed(s, 'r2', 'llm_cancelled');
    expect([s.answer, s.cancelled, s.streaming]).toEqual(['старый ответ', false, false]);
    expect(problems(s)).toEqual([]);
  });
});

describe('bottom line', () => {
  it('says what happens next when the call audio is gone', () => {
    const s = new OverlayStore();
    s.audioLost = true;
    expect(problems(s)[0]!.text).toBe('Звук звонка пропал. Если не вернётся, запись остановится через 60 мин тишины');
    s.stopAfterLostMin = 0;
    expect(problems(s)[0]!.text).toBe('Звук звонка пропал. Если звонок окончен, остановите запись');
    s.applyLlm({ type: 'start', req_id: 'r', qa_id: 'q' });
    s.applyLlm({ type: 'delta', req_id: 'r', text: 'x' });
    s.aiIssue = 'credit';
    expect(problems(s).map((p) => p.text)).toEqual(['Звук звонка пропал', ot('overlay.noCredit.unnamed', 'ru')]);
  });
  it('keeps saying why the transcript stopped when the folder became local only', () => {
    const s = new OverlayStore();
    s.lang = 'ru';
    s.cloudCut = true;
    s.applyStt({ stream: 'me', utt: 1, rev: 1, kind: 'final', t_start: 0, t_end: 1, text: 'x' } as never);
    expect(problems(s)).toEqual([{ id: 'cloud-cut', text: ot('overlay.cloudCut', 'ru') }]);
  });

  it('says nothing about the transcript that would contradict the cut', () => {
    const s = new OverlayStore();
    s.cloudCut = true;
    s.sttDropped = true;
    s.sttError = { recoverable: true } as never;
    expect(problems(s).map((p) => p.id)).toEqual(['cloud-cut']);
    s.sttError = { recoverable: false } as never;
    expect(problems(s).map((p) => p.id)).toEqual(['cloud-cut']);
    expect(readFileSync(new URL('./Header.svelte', import.meta.url), 'utf8')).toContain('store.sttBehind > 0 && !store.cloudCut');
  });

  it('takes the cut from the session the core reports', () => {
    expect(readFileSync(new URL('./tauri.ts', import.meta.url), 'utf8')).toContain('store.cloudCut = e.cloud_cut ?? false');
  });

  it('a notice stands above the problems and leaves after eight seconds', () => {
    vi.useFakeTimers();
    try {
      const s = new OverlayStore();
      s.audioLost = true;
      s.micIssue = 'no_permission';
      s.micWarning();
      const { body } = render(Hints, { props: { store: s, source } });
      expect(body.indexOf('Нет доступа к микрофону')).toBeLessThan(body.indexOf('Звук звонка пропал'));
      vi.advanceTimersByTime(8_000);
      expect(s.note).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });
  it('shows a shared app error once', () => {
    const s = new OverlayStore();
    s.notice = 'io';
    expect(problems(s)).toEqual([{ id: 'app-notice', text: et('error.io', 'ru') }]);
  });
});

describe('header', () => {
  const head = (f: (s: OverlayStore) => void) => {
    const s = new OverlayStore();
    s.phase = 'recording';
    f(s);
    return render(Header, { props: { store: s, source } }).body;
  };
  it('tells a missing microphone from one turned off by hand', () => {
    expect(head((s) => (s.micIssue = 'not_found'))).toMatch(/class="stop mic nomic/);
    expect(head((s) => { s.micOn = false; s.micIssue = 'not_found'; })).toMatch(/class="stop mic muted/);
  });
  it('shows that others see the overlay and hides the buttons without a call', () => {
    expect(head((s) => (s.captureVisible = true))).toContain('Виден всем');
    expect(head((s) => (s.phase = 'idle'))).not.toContain('ov-mic');
  });
});

describe('reading aloud and live coding', () => {
  const me = (s: OverlayStore, utt: number, text: string) => s.applyStt({ stream: 'me', utt, rev: 0, kind: 'final', text, lang: null, t_start_ns: 0, t_audio_end_ns: 0, t_emit_ns: 0 });
  const text = 'Маржа выросла до двадцати трёх процентов. Но часть роста разовая и не повторится. Главная причина в партнёрском канале.';
  it('ignores words said before the answer and shortens the window after the second sentence', () => {
    const s = new OverlayStore();
    me(s, 1, 'маржа выросла до двадцати трёх процентов');
    answered(s, 'r', text);
    expect(s.said).toBe(-1);
    me(s, 2, 'Маржа выросла до двадцати трёх процентов');
    expect([s.said, s.short]).toEqual([0, null]);
    me(s, 3, 'но часть роста разовая и не повторится');
    expect([s.said, s.short]).toEqual([1, 'reading']);
    s.full = true;
    expect(s.short).toBeNull();
  });
  it('names the key that does not work', () => {
    const s = new OverlayStore();
    s.holdDegraded = true;
    expect(problems(s)[0]?.text).toBe('Ctrl не работает: нужен доступ «Мониторинг ввода»');
  });
  it('does not follow in a lecture', () => {
    const s = new OverlayStore();
    s.setScenario('listen');
    answered(s, 'r', text);
    me(s, 2, 'Маржа выросла до двадцати трёх процентов');
    expect(s.said).toBe(-1);
  });
  it('asks for typed lines only for a live coding answer and stops with the next one', () => {
    const s = new OverlayStore();
    const seen: string[][] = [];
    s.onCode = (l) => seen.push(l);
    const code = 'Возьму словарь.\n**Шаг**\n```\na = 1\n\nb = 2\nc = 3\nd = 4\n```';
    answered(s, 'r1', code);
    expect([s.codeLine, seen]).toEqual([null, []]);
    answered(s, 'r2', code, 'livecode');
    expect([s.codeLine, seen]).toEqual([0, [['a = 1', 'b = 2', 'c = 3', 'd = 4']]]);
    s.setCodeLine(3);
    expect(s.short).toBe('code');
    answered(s, 'r3', 'просто ответ');
    expect([s.codeLine, seen.at(-1)]).toEqual([null, []]);
  });
});

describe('transcript lag ping', () => {
  it('is hidden by default and named in both languages', () => {
    const s = new OverlayStore();
    expect([s.sttBehind, s.sttDropped]).toEqual([0, false]);
    expect(ot('overlay.pingShort', 'ru', { n: 12 })).toBe('12 с');
    expect(ot('overlay.pingTitle', 'en', { n: 12 })).toBe('Transcript is 12 s behind');
    expect(readFileSync(new URL('./Header.svelte', import.meta.url), 'utf8')).toContain('store.sttBehind');
  });
});

describe('sources and refusals', () => {
  it('renders B19 sources once and hides the whole footer while streaming', () => {
    const s = new OverlayStore();
    const doc = { kind: 'doc' as const, id: 'doc-1', folder: { kind: 'unsorted' as const }, title: '01_SHPARGALKA_zakrepit', at_s: null, page: null, heading_path: [], chunk_id: null, pinned: false };
    s.applyLlm({ type: 'start', req_id: 'b19', qa_id: 'q' });
    s.applyLlm({ type: 'delta', req_id: 'b19', text: 'Начало ответа.' });
    s.applyLlm({ type: 'sources', req_id: 'b19', sources: [
      { ...doc, kind: 'instructions', id: 'folder-1', title: 'Инструкции папки' },
      ...Array.from({ length: 5 }, (_, i) => ({ ...doc, chunk_id: `chunk-${i}` })),
    ], withheld: 2, unsearched: false });
    s.imagesSent = 1;
    const streaming = render(Answer, { props: { store: s } }).body;
    expect(streaming).toContain('ans-cancel');
    expect(streaming).not.toContain('ans-copy');
    expect(streaming).not.toContain('ans-images');
    expect(streaming).not.toContain('class="srcs"');
    s.applyLlm({ type: 'done', req_id: 'b19', truncated: false, usage: null });
    const finished = render(Answer, { props: { store: s } }).body;
    expect(finished).not.toContain('ans-cancel');
    expect(finished).toContain('ans-copy');
    expect(finished).toContain('ans-images');
    expect(finished.match(/01_SHPARGALKA_zakrepit/g)).toHaveLength(2);
    expect(finished.indexOf('Начало ответа.')).toBeLessThan(finished.indexOf('ans-copy'));
  });

  it('keeps the sources of the current answer and clears them on the next ask', () => {
    const s = new OverlayStore();
    const src = { kind: 'doc', id: 'd1', folder: { kind: 'unsorted' }, title: 'Spec.pdf', at_s: null, page: 12, heading_path: [], chunk_id: null, pinned: false } as never;
    s.applyLlm({ type: 'start', req_id: 'r1', qa_id: 'q1' });
    s.applyLlm({ type: 'delta', req_id: 'r1', text: 'a' });
    s.applyLlm({ type: 'sources', req_id: 'other', sources: [src], withheld: 0, unsearched: false });
    expect(s.sources).toHaveLength(0);
    s.applyLlm({ type: 'sources', req_id: 'r1', sources: [src], withheld: 2, unsearched: false });
    expect(s.sources).toHaveLength(1);
    expect(s.withheld).toBe(2);
    s.applyLlm({ type: 'start', req_id: 'r2', qa_id: 'q2' });
    expect(s.sources).toHaveLength(1);
    s.applyLlm({ type: 'delta', req_id: 'r2', text: 'b' });
    expect(s.sources).toHaveLength(0);
  });

  it('remembers that the file search failed for this answer only', () => {
    const s = new OverlayStore();
    s.applyLlm({ type: 'start', req_id: 'r1', qa_id: 'q1' });
    s.applyLlm({ type: 'sources', req_id: 'r1', sources: [], withheld: 0, unsearched: true });
    s.applyLlm({ type: 'delta', req_id: 'r1', text: 'a' });
    expect(s.unsearched).toBe(true);
    s.applyLlm({ type: 'start', req_id: 'r2', qa_id: 'q2' });
    s.applyLlm({ type: 'delta', req_id: 'r2', text: 'b' });
    expect(s.unsearched).toBe(false);
  });

  it('shows why an ask was refused; a cancel is not an error', () => {
    const s = new OverlayStore();
    s.applyLlm({ type: 'start', req_id: 'r1', qa_id: 'q1' });
    s.applyLlm({ type: 'error', req_id: 'r1', error: { code: 'api_key_missing', params: {}, detail: null } });
    expect(s.answerError).toBe(true);
    expect(s.errorCode).toBe('api_key_missing');
    s.applyLlm({ type: 'start', req_id: 'r2', qa_id: 'q2' });
    s.applyLlm({ type: 'error', req_id: 'r2', error: { code: 'llm_cancelled', params: {}, detail: null } });
    expect(s.answerError).toBe(false);
    expect(s.streaming).toBe(false);
  });
});

describe('subtitle history (O6)', () => {
  const stt = (stream: 'me' | 'system', utt: number, kind: 'partial' | 'final', text: string, rev = 0) => ({ stream, utt, rev, kind, text, lang: null, t_start_ns: 0, t_audio_end_ns: 0, t_emit_ns: 0 });
  it('always ends with the newest line, corrections update in place', () => {
    const s = new OverlayStore();
    s.applyStt(stt('system', 5, 'final', 'старая'));
    s.applyStt(stt('me', 3, 'partial', 'эхо'));
    s.applyStt(stt('me', 3, 'final', ''));
    s.applyStt(stt('me', 4, 'partial', ''));
    expect(s.lines.map((l) => l.stream)).toEqual(['system']);
    s.applyStt(stt('system', 6, 'partial', 'нов'));
    s.applyStt(stt('system', 5, 'final', 'старая (исправлено)', 1));
    expect(s.lines.map((l) => l.text)).toEqual(['старая (исправлено)', 'нов']);
    expect(s.sub?.text).toBe('нов');
    s.applyStt(stt('system', 6, 'final', 'новая реплика', 1));
    expect(s.sub).toMatchObject({ text: 'новая реплика', partial: false });
  });
  it('an engine restart (lower utterance ids) is not dropped', () => {
    const s = new OverlayStore();
    s.applyStt(stt('system', 1_000_005, 'final', 'до рестарта'));
    s.applyStt(stt('system', 1, 'final', 'после рестарта'));
    expect(s.sub?.text).toBe('после рестарта');
  });
  it('keeps a bounded history and a superseded partial loses its caret', () => {
    const s = new OverlayStore();
    s.applyStt(stt('me', 1, 'partial', 'а'));
    for (let i = 2; i < 200; i++) s.applyStt(stt('system', i, 'final', `r${i}`));
    expect(s.lines.length).toBe(60);
    expect(s.lines.every((l) => !l.partial)).toBe(true);
    expect(s.sub?.text).toBe('r199');
  });
});

describe('microphone state', () => {
  it('defaults to on and follows the session', () => {
    const s = new OverlayStore();
    expect(s.micOn).toBe(true);
    s.micOn = false;
    expect(s.micOn).toBe(false);
  });
});

describe('scenario view state', () => {
  it('tracks the scenario template when the scenario changes', () => {
    const store = new OverlayStore();
    store.setScenario('assist');
    expect(store.templateId).toBe('brief');
    store.setScenario('run');
    expect(store.templateId).toBe('say');
    store.setScenario('listen');
    expect(store.templateId).toBe('explain');
    store.setScenario(null);
    expect(store.templateId).toBe('explain');
  });
});

describe('AI-down notice', () => {
  it('is cleared when a new call resets the overlay', () => {
    const s = new OverlayStore();
    s.aiIssue = 'offline';
    s.reset();
    expect(s.aiIssue).toBeNull();
  });
});

describe('typed code cannot be followed (B3)', () => {
  const answerWithCode = () => {
    const s = new OverlayStore();
    s.applyLlm({ type: 'start', req_id: 'r1', qa_id: 'q' });
    s.applyLlm({ type: 'meta', req_id: 'r1', template_id: 'livecode', images: 0 } as Parameters<OverlayStore['applyLlm']>[0]);
    s.applyLlm({ type: 'delta', req_id: 'r1', text: '**Считаю**\n```py\na = 1\n```', seq: 0 });
    s.applyLlm({ type: 'done', req_id: 'r1', truncated: false, usage: null });
    return s;
  };
  it('says so with the permission page and marks no step', () => {
    const s = answerWithCode();
    expect(s.codeLine).toBe(0);
    s.setCodeLine(null);
    const html = render(Answer, { props: { store: s, source: {} as OverlaySource } }).body;
    expect(html).not.toMatch(/class="cl[^"]*\b(now|ok)\b/);
    expect(html).not.toContain(ot('overlay.code.step', s.lang, { n: 1, all: 1 }));
    expect(problems(s)).toContainEqual({ id: 'follow-off', text: ot('overlay.followOff', s.lang), settings: 'permissions' });
    s.applyStt({ kind: 'final', stream: 'me', utt: 2, rev: 0, text: 'Считаю' } as Parameters<OverlayStore['applyStt']>[0]);
    expect(s.said).toBe(-1);
  });
  it('marks no blank line as the current step', () => {
    const s = new OverlayStore();
    s.applyLlm({ type: 'start', req_id: 'r1', qa_id: 'q' });
    s.applyLlm({ type: 'meta', req_id: 'r1', template_id: 'livecode', images: 0 } as Parameters<OverlayStore['applyLlm']>[0]);
    s.applyLlm({ type: 'delta', req_id: 'r1', text: '**Считаю**\n```py\na = 1\n\nb = 2\n```', seq: 0 });
    s.applyLlm({ type: 'done', req_id: 'r1', truncated: false, usage: null });
    const marked = () => render(Answer, { props: { store: s, source: {} as OverlaySource } }).body.match(/class="cl[^"]*\b(now|ok)\b[^"]*"/g) ?? [];
    s.setCodeLine(null);
    expect(marked()).toEqual([]);
    s.setCodeLine(1);
    expect(marked()).toHaveLength(2);
    const html = render(Answer, { props: { store: s, source: {} as OverlaySource } }).body;
    expect(html.match(/<button[^>]*class="cl\b/g)).toHaveLength(2);
    expect(html.match(/<div[^>]*class="cl\b[^>]*role="presentation"|<div[^>]*role="presentation"[^>]*class="cl\b/g)).toHaveLength(1);
  });
  it('a click still marks the step by hand, and the notice stays', () => {
    const s = answerWithCode();
    s.setCodeLine(null);
    s.setCodeLine(1);
    expect(s.codeLine).toBe(1);
    expect(problems(s).map((p) => p.id)).toEqual(['follow-off']);
  });
  it('keeps the place already followed when the listener dies later', () => {
    const s = answerWithCode();
    s.setCodeLine(1);
    s.setCodeLine(null);
    expect(s.codeLine).toBe(1);
  });
  it('is forgotten with the answer', () => {
    const s = answerWithCode();
    s.setCodeLine(null);
    s.applyLlm({ type: 'start', req_id: 'r2', qa_id: 'q2' });
    s.applyLlm({ type: 'delta', req_id: 'r2', text: 'b', seq: 0 });
    expect(problems(s)).toEqual([]);
  });
});

describe('no money on the service', () => {
  const refuse = (s: OverlayStore, code: 'no_credit' | 'api_key_rejected', service: string) => {
    for (const stream of ['system', 'me'] as const) s.applySttError({ stream, recoverable: false, code, service });
  };
  const aiFails = (s: OverlayStore, service?: string, code = 'no_credit') => {
    s.applyLlm({ type: 'start', req_id: 'n', qa_id: 'q' });
    s.applyLlm({ type: 'error', req_id: 'n', error: { code: code as never, params: service ? { service } : {}, detail: null } });
  };
  const answered = (s: OverlayStore) => {
    s.applyLlm({ type: 'start', req_id: 'a', qa_id: 'q' });
    s.applyLlm({ type: 'delta', req_id: 'a', text: 'x' });
    s.applyLlm({ type: 'done', req_id: 'a', truncated: false, usage: null });
  };
  const make = (lang: 'ru' | 'en') => {
    const s = new OverlayStore();
    s.lang = lang;
    s.phase = 'recording';
    return s;
  };
  const source = {} as OverlaySource;
  const buttons = (s: OverlayStore) => (render(Answer, { props: { store: s } }).body + render(Hints, { props: { store: s, source } }).body).split('data-testid="open-settings"').length - 1;

  it('uses the approved Russian words', () => {
    const s = make('ru');
    refuse(s, 'no_credit', 'Soniox');
    aiFails(s, 'OpenRouter');
    expect(answerProblem(s)!.text).toBe('Кончились деньги на Soniox и OpenRouter');
    expect(ot('overlay.badKey', 'ru', { a: 'Soniox' })).toBe('Ключ Soniox не подходит');
    expect(ot('overlay.sttNotStarted', 'ru')).toBe('Расшифровка не началась');
    expect(ot('overlay.noCredit.unnamed', 'ru')).toBe('Кончились деньги у провайдера');
  });

  for (const lang of ['ru', 'en'] as const) {
    const one = (a: string) => ot('overlay.noCredit', lang, { a });
    const both = ot('overlay.noCredit.both', lang, { a: 'Soniox', b: 'OpenRouter' });

    it(`speech money is a bottom line, and the subtitles say the transcript did not start (${lang})`, () => {
      const s = make(lang);
      refuse(s, 'no_credit', 'Soniox');
      expect(problems(s)).toEqual([{ id: 'stt-failed', text: one('Soniox'), settings: 'providers' }]);
      expect(render(Subtitle, { props: { store: s } }).body).toContain(ot('overlay.sttNotStarted', lang));
      expect(buttons(s)).toBe(1);
      s.applyStt({ stream: 'me', utt: 1, rev: 0, kind: 'final', text: 'x', lang: null, t_start_ns: 0, t_audio_end_ns: 0, t_emit_ns: 0 });
      expect(render(Subtitle, { props: { store: s } }).body).not.toContain(ot('overlay.sttNotStarted', lang));
    });

    it(`AI money with no answer yet stands in the answer's place with settings, not retry (${lang})`, () => {
      const s = make(lang);
      aiFails(s, 'OpenRouter');
      expect(answerProblem(s)).toEqual({ id: 'answer', text: one('OpenRouter'), settings: 'providers' });
      expect(problems(s)).toEqual([]);
      expect(render(Answer, { props: { store: s } }).body).toContain(one('OpenRouter'));
      expect(buttons(s)).toBe(1);
    });

    it(`AI money under an old answer is a bottom line (${lang})`, () => {
      const s = make(lang);
      answered(s);
      aiFails(s, 'DeepSeek');
      expect(problems(s)).toEqual([{ id: 'answer', text: one('DeepSeek'), settings: 'providers' }]);
      expect(buttons(s)).toBe(1);
    });

    it(`both under an old answer are one bottom line (${lang})`, () => {
      const s = make(lang);
      answered(s);
      refuse(s, 'no_credit', 'Soniox');
      aiFails(s, 'OpenRouter');
      expect(problems(s)).toEqual([{ id: 'answer', text: both, settings: 'providers' }]);
      expect(buttons(s)).toBe(1);
    });

    it(`both with no answer yet are one line in the answer's place (${lang})`, () => {
      const s = make(lang);
      refuse(s, 'no_credit', 'Soniox');
      aiFails(s, 'OpenRouter');
      expect(answerProblem(s)!.text).toBe(both);
      expect(problems(s)).toEqual([]);
      expect(buttons(s)).toBe(1);
    });

    it(`an AI service without a name is the provider (${lang})`, () => {
      const s = make(lang);
      aiFails(s);
      expect(answerProblem(s)!.text).toBe(ot('overlay.noCredit.unnamed', lang));
      refuse(s, 'no_credit', 'Soniox');
      expect(answerProblem(s)!.text).toBe(ot('overlay.noCredit.andProvider', lang, { a: 'Soniox' }));
    });

    it(`a rejected speech key has its own line (${lang})`, () => {
      const s = make(lang);
      refuse(s, 'api_key_rejected', 'Soniox');
      expect(problems(s)).toEqual([{ id: 'stt-failed', text: ot('overlay.badKey', lang, { a: 'Soniox' }), settings: 'providers' }]);
      expect(render(Subtitle, { props: { store: s } }).body).toContain(ot('overlay.sttNotStarted', lang));
    });
  }

  it('takes the health notice with its service, and offline on the AI keeps the speech money line', () => {
    const s = make('ru');
    s.aiIssue = 'credit';
    s.aiService = 'OpenRouter';
    expect(answerProblem(s)!.text).toBe(ot('overlay.noCredit', 'ru', { a: 'OpenRouter' }));
    refuse(s, 'no_credit', 'Soniox');
    aiFails(s, undefined, 'network');
    expect(answerProblem(s)!.text).toBe(ot('overlay.answer.offlineFirst', 'ru'));
    expect(problems(s).map((p) => p.text)).toEqual([ot('overlay.noCredit', 'ru', { a: 'Soniox' })]);
  });

  it('keeps the speech money line when the other stream only lost its tail, and the cut wins over both', () => {
    const s = make('ru');
    s.applySttError({ stream: 'me', recoverable: false, code: 'stt_cloud_late', service: 'Soniox' });
    s.applySttError({ stream: 'system', recoverable: false, code: 'no_credit', service: 'Soniox' });
    expect(problems(s)[0]!.text).toBe(ot('overlay.noCredit', 'ru', { a: 'Soniox' }));
    s.cloudCut = true;
    expect(problems(s).map((p) => p.id)).toEqual(['cloud-cut']);
  });

  for (const [name, fail, stt] of [
    ['a rejected speech key and AI money', (s: OverlayStore) => aiFails(s, 'OpenRouter'), 'api_key_rejected'],
    ['speech money and a rejected AI key', (s: OverlayStore) => aiFails(s, undefined, 'api_key_rejected'), 'no_credit'],
  ] as const) {
    it(`${name}: the speech line stands above and only the AI one has the button`, () => {
      const s = make('ru');
      answered(s);
      refuse(s, stt, 'Soniox');
      fail(s);
      expect(problems(s).map((p) => [p.id, p.settings])).toEqual([['stt-failed', undefined], ['answer', 'providers']]);
      expect(buttons(s)).toBe(1);
      const first = make('ru');
      refuse(first, stt, 'Soniox');
      fail(first);
      expect(problems(first).map((p) => [p.id, p.settings])).toEqual([['stt-failed', undefined]]);
      expect(answerProblem(first)!.settings).toBe('providers');
      expect(buttons(first)).toBe(1);
    });
  }

  it('keeps the speech button when the AI line does not open the providers page', () => {
    const s = make('ru');
    answered(s);
    refuse(s, 'api_key_rejected', 'Soniox');
    aiFails(s, undefined, 'network');
    expect(problems(s).map((p) => [p.id, p.settings])).toEqual([['answer', undefined], ['stt-failed', 'providers']]);
  });

  for (const code of ['no_credit', 'api_key_rejected'] as const) {
    it(`a later lost tail does not overwrite ${code} on the same stream`, () => {
      const s = make('ru');
      s.applySttError({ stream: 'me', recoverable: false, code, service: 'Soniox' });
      const before = problems(s);
      s.applySttError({ stream: 'me', recoverable: false, code: 'stt_cloud_late', service: 'Soniox' });
      expect(problems(s)).toEqual(before);
    });
  }

  for (const lang of ['ru', 'en'] as const) {
    for (const [code, issue, named, nameless] of [
      ['api_key_rejected', 'key', ot('overlay.badKey', lang, { a: 'DeepSeek' }), ot('overlay.answer.badKey', lang)],
      ['api_key_missing', 'no_key', ot('overlay.answer.noKey', lang, { a: 'DeepSeek' }), et('error.api_key_missing', lang)],
    ] as const) {
      it(`${code} names the AI service, from a question and from the health notice (${lang})`, () => {
        for (const [service, text] of [['DeepSeek', named], [undefined, nameless]] as const) {
          const asked = make(lang);
          aiFails(asked, service, code);
          expect(answerProblem(asked)).toEqual({ id: 'answer', text, settings: 'providers' });
          const health = make(lang);
          health.aiIssue = issue;
          health.aiService = service ?? null;
          expect(answerProblem(health)).toEqual({ id: 'answer', text, settings: 'providers' });
          expect(buttons(health)).toBe(1);
        }
      });
    }

    it(`both keys rejected: speech above, AI below with the one button (${lang})`, () => {
      const lines = [ot('overlay.badKey', lang, { a: 'Soniox' }), ot('overlay.badKey', lang, { a: 'OpenRouter' })];
      const s = make(lang);
      answered(s);
      refuse(s, 'api_key_rejected', 'Soniox');
      aiFails(s, 'OpenRouter', 'api_key_rejected');
      expect(problems(s).map((p) => [p.text, p.settings])).toEqual([[lines[0], undefined], [lines[1], 'providers']]);
      expect(buttons(s)).toBe(1);
      const first = make(lang);
      refuse(first, 'api_key_rejected', 'Soniox');
      aiFails(first, 'OpenRouter', 'api_key_rejected');
      expect(problems(first).map((p) => [p.text, p.settings])).toEqual([[lines[0], undefined]]);
      expect(answerProblem(first)!.text).toBe(lines[1]);
      expect(buttons(first)).toBe(1);
    });
  }

  it('does not carry a name over from an earlier failure', () => {
    const s = make('ru');
    aiFails(s, 'OpenRouter');
    aiFails(s, undefined, 'api_key_rejected');
    expect(answerProblem(s)!.text).toBe(ot('overlay.answer.badKey', 'ru'));
  });

  it('a new answer clears the AI part, a new call clears both', () => {
    const s = make('ru');
    refuse(s, 'no_credit', 'Soniox');
    aiFails(s, 'OpenRouter');
    answered(s);
    expect(problems(s).map((p) => p.text)).toEqual([ot('overlay.noCredit', 'ru', { a: 'Soniox' })]);
    aiFails(s, 'OpenRouter');
    s.reset();
    expect(problems(s)).toEqual([]);
    expect(answerProblem(s)).toBeNull();
  });
});
