import { expect, test, type Page } from '@playwright/test';
import type { OverlayStore } from '../src/overlay/store.svelte';
import type { SourceRef } from '../src/lib/ipc/bindings';
import { measureContrast } from './lib/contrast';

test.use({ viewport: { width: 600, height: 384 }, locale: 'en-US', timezoneId: 'UTC' });

const base: SourceRef = { kind: 'doc', id: 'doc-1', folder: { kind: 'unsorted' }, title: '01_SHPARGALKA_zakrepit', at_s: null, page: 3, heading_path: [], chunk_id: 'c1', pinned: false };
const REFS: SourceRef[] = [
  { ...base, kind: 'instructions', id: 'folder-1', title: 'Инструкции папки', page: null, chunk_id: null, cite: 1 },
  { ...base, cite: 2 },
  { ...base, chunk_id: 'c2', page: 5, cite: 2 },
  { ...base, id: 'doc-2', title: 'Прайс-лист 2026 (финальный)', page: null, chunk_id: 'c3', cite: 3 },
  { ...base, id: 'doc-3', title: 'Договор поставки с Acme Corp', page: 12, chunk_id: 'c4', cite: 4 },
  { ...base, id: 'doc-4', title: 'Notes', kind: 'transcript', at_s: 754, page: null, chunk_id: 'c5', cite: 5 },
];
const LONG = 'Ставка по договору составляет **5%** [2], но для крупных заказов действует скидка до конца квартала [1][3]. Срок оплаты — 30 дней после приёмки [4], штраф за просрочку 0,1% в день. По предыдущему разговору вы обсуждали поэтапную поставку [5].\n\nКоротко для ответа: назовите ставку, упомяните скидку и уточните, что сроки оплаты фиксированы. Если спросят про штрафы, сошлитесь на раздел 4 договора. Дополнительно стоит предложить созвон на следующей неделе, чтобы согласовать график поставок и подтвердить объёмы на четвёртый квартал.';
const SHORT = 'Ставка **5%**, срок оплаты 30 дней.';

type W = { __ovStore: OverlayStore; __ovOpened?: SourceRef[]; __ovResize?: string[] };
const PX = [14, 18] as const;
const LANGS = ['ru', 'en'] as const;

async function open(page: Page, q: string, px: number, lang: 'ru' | 'en' = 'ru') {
  await page.goto(`/overlay.html?${q}&still=1&expose=1&t=60&bare=1&bg=dark&lang=${lang}`);
  await page.waitForSelector('.ov');
  await page.evaluate((px) => ((window as unknown as W).__ovStore.fontPx = px), px);
}

async function answer(page: Page, text: string, opts: { done?: boolean; sources?: boolean; images?: number; cancel?: boolean } = {}) {
  await page.evaluate(
    ({ text, refs, o }) => {
      const s = (window as unknown as W).__ovStore;
      s.applyLlm({ type: 'start', req_id: 'g', qa_id: 'q-g' as never });
      if (o.images) s.applyLlm({ type: 'meta', req_id: 'g', model: 'deepseek/deepseek-v4.1-flash', images: o.images } as never);
      if (o.sources) s.applyLlm({ type: 'sources', req_id: 'g', sources: refs, withheld: 0 });
      s.applyLlm({ type: 'delta', req_id: 'g', seq: 0, text });
      if (o.cancel) s.applyLlm({ type: 'error', req_id: 'g', error: { code: 'llm_cancelled', params: {}, detail: null } as never });
      else if (o.done !== false) s.applyLlm({ type: 'done', req_id: 'g', truncated: false, usage: null });
    },
    { text, refs: REFS, o: opts },
  );
  await page.waitForTimeout(300);
}

const rect = (page: Page, sel: string) => page.locator(sel).first().evaluate((e) => { const r = e.getBoundingClientRect(); return { x: r.x, y: r.y, w: r.width, h: r.height, r: r.right, b: r.bottom }; });

for (const lang of LANGS) {
  for (const px of PX) {
    test(`header: mode and template chips never shrink, the badge collapses to its dot (${lang} ${px}px)`, async ({ page }) => {
      await open(page, 'mode=interactive&capvis=1&scenario=assist', px, lang);
      await page.evaluate(() => (window as unknown as W).__ovStore.setQueue(2, []));
      await page.waitForTimeout(150);
      const h = await page.evaluate(() => {
        const labels = [...document.querySelectorAll<HTMLElement>('.head .tpl .lbl')].map((e) => ({ t: e.textContent, over: e.scrollWidth > e.clientWidth + 0.5 }));
        const head = document.querySelector('.head')!.getBoundingClientRect();
        const last = document.querySelector('.head')!.lastElementChild!.getBoundingClientRect();
        const b = document.querySelector<HTMLElement>('[data-testid=ov-capture-badge]')!;
        return { labels, fits: last.right <= head.right - 15, dot: b.classList.contains('dot'), aria: b.getAttribute('aria-label'), title: b.title, text: b.textContent, w: b.getBoundingClientRect().width };
      });
      expect(h.labels).toHaveLength(2);
      for (const l of h.labels) expect(l.over, `${l.t} is ellipsized`).toBe(false);
      expect(h.fits).toBe(true);
      expect(h.dot).toBe(true);
      expect(h.w).toBeLessThan(30);
      expect(h.aria).toBe(lang === 'ru' ? 'Виден на записи' : 'Visible on recording');
      expect(h.title).toContain(h.aria!);
      expect(h.text).toContain(h.aria!);
    });
  }
}

test('header: with room to spare the badge shows its full text (measured, not a breakpoint)', async ({ page }) => {
  await page.setViewportSize({ width: 900, height: 384 });
  await open(page, 'mode=interactive&capvis=1&scenario=assist', 14, 'ru');
  const h = await page.evaluate(() => {
    const b = document.querySelector<HTMLElement>('[data-testid=ov-capture-badge]')!;
    return { dot: b.classList.contains('dot'), w: b.getBoundingClientRect().width };
  });
  expect(h.dot).toBe(false);
  expect(h.w).toBeGreaterThan(100);
  await page.setViewportSize({ width: 600, height: 384 });
  await expect.poll(() => page.locator('[data-testid=ov-capture-badge]').evaluate((e) => e.classList.contains('dot'))).toBe(true);
});

for (const px of PX) {
  test(`sources: one row, scrollable, faded edge, wheel scrolls it sideways (${px}px)`, async ({ page }) => {
    await open(page, 'mode=interactive&scenario=assist', px);
    await answer(page, LONG, { sources: true });
    const row = page.getByTestId('ans-srcs');
    const g = await row.evaluate((e) => {
      const tops = [...e.querySelectorAll<HTMLElement>('button')].map((b) => b.offsetTop);
      return { n: tops.length, oneRow: new Set(tops).size === 1, over: e.scrollWidth > e.clientWidth, fadeR: e.hasAttribute('data-fade-r'), wraps: getComputedStyle(e).flexWrap };
    });
    expect(g.n).toBe(5);
    expect(g.oneRow).toBe(true);
    expect(g.wraps).toBe('nowrap');
    expect(g.over).toBe(true);
    expect(g.fadeR).toBe(true);
    await row.scrollIntoViewIfNeeded();
    const r = await row.evaluate((e) => {
      const b = e.getBoundingClientRect();
      const ev = new WheelEvent('wheel', { deltaY: 120, bubbles: true, cancelable: true, clientX: b.x + 20, clientY: b.y + 6 });
      e.dispatchEvent(ev);
      return { prevented: ev.defaultPrevented, left: e.scrollLeft };
    });
    expect(r.prevented).toBe(true);
    expect(r.left).toBeGreaterThan(0);
    const c = await row.evaluate((e) => {
      const before = e.scrollLeft;
      const b = e.getBoundingClientRect();
      e.firstElementChild!.dispatchEvent(new WheelEvent('wheel', { deltaY: 60, ctrlKey: true, bubbles: true, cancelable: true, clientX: b.x + 20, clientY: b.y + 6 }));
      return { before, after: e.scrollLeft };
    });
    expect(c.after).toBeGreaterThan(c.before);
    await row.evaluate((e) => { e.scrollLeft = 40; });
    await expect(row).toHaveAttribute('data-fade-l', '');
  });
}

test('sources: citation pills still open their file, numbered chips stay matched to the pills', async ({ page }) => {
  await open(page, 'mode=interactive&scenario=assist', 14);
  await answer(page, LONG, { sources: true });
  const pills = await page.getByTestId('cite').evaluateAll((els) => els.map((e) => e.textContent));
  expect(pills).toEqual(['2', '1', '3', '4', '5']);
  await page.getByTestId('cite').nth(3).click({ force: true });
  const opened = await page.evaluate(() => (window as unknown as W).__ovOpened!.map((s) => s.title));
  expect(opened).toEqual(['Договор поставки с Acme Corp']);
  const chips = await page.getByTestId('ans-srcs').locator('button').allTextContents();
  for (const n of [1, 2, 3, 4, 5]) expect(chips.some((c) => c.startsWith(`${n} ·`) || c.startsWith(`${n}.`) || c.includes(String(n)))).toBe(true);
});

for (const px of PX) {
  test(`done: a long answer is parked at its START on a line boundary, the pill never covers text (${px}px)`, async ({ page }) => {
    await open(page, 'mode=interactive&scenario=assist&my=listening', px);
    await answer(page, LONG, { sources: true });
    const g = await page.getByTestId('ans-body').evaluate((body) => {
      const bt = body.querySelector('.bt')!;
      const range = document.createRange();
      range.selectNodeContents(bt);
      const rects = [...range.getClientRects()].filter((r) => r.width > 1);
      const b = body.getBoundingClientRect();
      const first = rects.reduce((a, r) => (r.top < a.top ? r : a), rects[0]!);
      const more = document.querySelector('[data-testid=ans-more]')?.getBoundingClientRect();
      const overlap = more ? rects.some((r) => !(more.right <= r.left || more.left >= r.right || more.bottom <= r.top || more.top >= r.bottom)) : null;
      return { top: body.scrollTop, over: body.scrollHeight > body.clientHeight, firstTop: first.top - b.top, line: parseFloat(getComputedStyle(body).lineHeight), more: !!more, overlap };
    });
    expect(g.over).toBe(true);
    expect(g.top).toBe(0);
    expect(g.firstTop).toBeGreaterThanOrEqual(-0.5);
    expect(g.firstTop).toBeLessThan(g.line);
    expect(g.more).toBe(true);
    expect(g.overlap).toBe(false);
    const end = await page.getByTestId('ans-body').evaluate((e) => { e.scrollTop = e.scrollHeight; return { top: e.scrollTop, line: parseFloat(getComputedStyle(e).lineHeight) }; });
    expect(end.top % end.line === 0 || Math.abs((end.top % end.line) - end.line) < 1.5 || end.top % end.line < 1.5).toBe(true);
  });
}

test('done: a reader who scrolled during the stream keeps their position', async ({ page }) => {
  await open(page, 'mode=interactive&scenario=assist', 14);
  await answer(page, LONG, { done: false });
  const body = page.getByTestId('ans-body');
  await body.evaluate((e) => { e.scrollTop = 40; });
  await page.waitForTimeout(120);
  await page.evaluate(() => (window as unknown as W).__ovStore.applyLlm({ type: 'done', req_id: 'g', truncated: false, usage: null }));
  await page.waitForTimeout(300);
  expect(await body.evaluate((e) => e.scrollTop)).toBe(40);
});

test('done: a new ask starts over (parked at the start again, not stuck on the old position)', async ({ page }) => {
  await open(page, 'mode=interactive&scenario=assist', 14);
  await answer(page, LONG);
  const body = page.getByTestId('ans-body');
  await body.evaluate((e) => { e.scrollTop = 60; });
  await page.waitForTimeout(100);
  await page.evaluate(({ t }) => {
    const s = (window as unknown as W).__ovStore;
    s.applyLlm({ type: 'start', req_id: 'g2', qa_id: 'q2' as never });
    s.applyLlm({ type: 'delta', req_id: 'g2', seq: 0, text: t });
    s.applyLlm({ type: 'done', req_id: 'g2', truncated: false, usage: null });
  }, { t: LONG });
  await page.waitForTimeout(300);
  expect(await body.evaluate((e) => e.scrollTop)).toBe(0);
});

for (const px of PX) {
  test(`footer: Copy is whole inside the answer area, on one row with «Ответ отменён», nothing overlaps (${px}px)`, async ({ page }) => {
    await open(page, 'mode=interactive&scenario=assist&my=listening', px);
    await answer(page, LONG.slice(0, 140), { cancel: true });
    const body = page.getByTestId('ans-body');
    await body.evaluate((e) => { e.scrollTop = e.scrollHeight; });
    const g = await page.evaluate(() => {
      const c = document.querySelector('[data-testid=ans-copy]')!.getBoundingClientRect();
      const n = document.querySelector('.answer-status')!.getBoundingClientRect();
      const b = document.querySelector('[data-testid=ans-body]')!.getBoundingClientRect();
      const my = document.querySelector('.my')!.getBoundingClientRect();
      return { inBody: c.top >= b.top - 0.5 && c.bottom <= b.bottom + 0.5 && n.top >= b.top - 0.5 && n.bottom <= b.bottom + 0.5, apart: c.right <= n.left || n.right <= c.left, sameRow: Math.abs((c.top + c.bottom) / 2 - (n.top + n.bottom) / 2) <= 3, clearOfStrip: c.bottom <= my.top + 0.5 };
    });
    expect(g).toEqual({ inBody: true, apart: true, sameRow: true, clearOfStrip: true });
  });

  test(`footer: a short finished answer shows Copy whole without any scrolling (${px}px)`, async ({ page }) => {
    await open(page, 'mode=interactive&scenario=assist&my=listening', px);
    await answer(page, SHORT, { images: 2 });
    const g = await page.evaluate(() => {
      const c = document.querySelector('[data-testid=ans-copy]')!.getBoundingClientRect();
      const b = document.querySelector('[data-testid=ans-body]')!.getBoundingClientRect();
      return { inBody: c.top >= b.top - 0.5 && c.bottom <= b.bottom + 0.5 };
    });
    expect(g.inBody).toBe(true);
  });
}

for (const lang of LANGS) {
  for (const px of PX) {
    test(`budget: the densest layout keeps >= 4 answer lines, «Мой ответ» shrinks to one line (${lang} ${px}px)`, async ({ page }) => {
      await open(page, 'mode=interactive&my=listening&capvis=1&scenario=assist', px, lang);
      await page.evaluate(() => (window as unknown as W).__ovStore.setQueue(2, []));
      await answer(page, LONG, { sources: true, images: 2 });
      const g = await page.evaluate(() => {
        const body = document.querySelector<HTMLElement>('[data-testid=ans-body]')!;
        const my = document.querySelector('.my')!.getBoundingClientRect();
        return { lines: body.clientHeight / parseFloat(getComputedStyle(body).lineHeight), tight: document.querySelector('.ov')!.getAttribute('data-tight'), myH: my.height, inp: document.querySelector('.inp input')!.getBoundingClientRect().bottom <= window.innerHeight };
      });
      expect(g.lines).toBeGreaterThanOrEqual(4 - 0.05);
      if (px === 18) expect(g.tight).not.toBeNull();
      if (g.tight) expect(g.myH).toBeLessThanOrEqual(40);
      expect(g.inp).toBe(true);
    });
  }
}

test('budget: a roomy window (resized by the person) keeps the full «Мой ответ» strip and the hints', async ({ page }) => {
  await page.setViewportSize({ width: 800, height: 560 });
  await open(page, 'mode=interactive&my=listening&scenario=assist', 18);
  await answer(page, LONG, { sources: true });
  const g = await page.evaluate(() => ({ tight: document.querySelector('.ov')!.getAttribute('data-tight'), my: document.querySelector('.my')!.getBoundingClientRect().height }));
  expect(g.tight).toBeNull();
  expect(g.my).toBeGreaterThan(48);
  await page.setViewportSize({ width: 600, height: 384 });
  await expect.poll(() => page.evaluate(() => document.querySelector('.ov')!.getAttribute('data-tight'))).not.toBeNull();
});

test('resize handles: bottom edge and corner exist while clickable, never while click-through, and report pointer deltas', async ({ page }) => {
  await open(page, 'mode=passive&scenario=assist', 14);
  await expect(page.getByTestId('ov-resize')).toHaveCount(0);
  await page.evaluate(() => (window as unknown as W).__ovStore.setMode('interactive'));
  const edge = page.getByTestId('ov-resize');
  const corner = page.getByTestId('ov-resize-corner');
  await expect(edge).toBeVisible();
  expect(await edge.evaluate((e) => getComputedStyle(e).cursor)).toBe('ns-resize');
  expect(await corner.evaluate((e) => getComputedStyle(e).cursor)).toBe('nwse-resize');
  const eb = (await edge.boundingBox())!;
  expect(eb.y + eb.height).toBeGreaterThan(380);
  await page.mouse.move(eb.x + eb.width / 2, eb.y + 4);
  await page.mouse.down();
  await page.mouse.move(eb.x + eb.width / 2 + 30, eb.y + 44, { steps: 3 });
  await page.mouse.up();
  const calls = await page.evaluate(() => (window as unknown as W).__ovResize!);
  expect(calls[0]).toBe('start');
  expect(calls.at(-1)).toBe('end');
  const last = calls.filter((c) => c.startsWith('to')).at(-1)!.split(' ').map(Number);
  expect(last[1]).toBe(0);
  expect(Math.abs(last[2]!)).toBeGreaterThan(30);
  await page.evaluate(() => ((window as unknown as W).__ovResize = []));
  const cb = (await corner.boundingBox())!;
  await page.mouse.move(cb.x + cb.width - 5, cb.y + cb.height - 5);
  await page.mouse.down();
  await page.mouse.move(cb.x + cb.width - 5 + 20, cb.y + cb.height - 5 + 10, { steps: 2 });
  await page.mouse.up();
  const cc = (await page.evaluate(() => (window as unknown as W).__ovResize!)).filter((c) => c.startsWith('to')).at(-1)!.split(' ').map(Number);
  expect(Math.abs(cc[1]!)).toBeGreaterThan(10);
  expect(Math.abs(cc[2]!)).toBeGreaterThan(5);
});

test('resize ends when the button is no longer held, even if its release was lost', async ({ page }) => {
  await open(page, 'mode=interactive&scenario=assist', 14);
  const b = (await page.getByTestId('ov-resize-corner').boundingBox())!;
  const [x, y] = [b.x + b.width - 5, b.y + b.height - 5];
  await page.evaluate(() => window.addEventListener('pointerup', (e) => e.stopImmediatePropagation(), { capture: true, once: true }));
  await page.evaluate(() => window.addEventListener('lostpointercapture', (e) => e.stopImmediatePropagation(), { capture: true, once: true }));
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x - 10, y - 10);
  await page.mouse.up();
  await page.mouse.move(x - 8, y - 8);
  await page.mouse.move(x - 4, y - 4);
  const calls: string[] = await page.evaluate(() => Reflect.get(window, '__ovResize'));
  expect(calls.filter((c) => c === 'end')).toHaveLength(1);
  expect(calls.at(-1)).toBe('end');
});

for (const sc of ['listen', 'run', 'assist'] as const) {
  test(`chain: «Мой ответ» is a step of Assist only (${sc})`, async ({ page }) => {
    await open(page, `scenario=${sc}`, 14);
    const steps = await page.locator('.chain > span').allTextContents();
    expect(steps).toEqual(sc === 'assist' ? ['Вопрос', 'Подсказка ИИ', 'Мой ответ'] : ['Вопрос', 'Подсказка ИИ']);
  });
}

for (const px of PX) {
  test(`scenario prompt: aligned with the other rows, scales with the text, template chip hidden until a scenario is chosen (${px}px)`, async ({ page }) => {
    await open(page, 'scenario=null&mode=interactive', px);
    await page.evaluate(() => (window as unknown as W).__ovStore.reset());
    await expect(page.getByTestId('scenario-prompt')).toBeVisible();
    await expect(page.locator('.head .tpl-wrap')).toHaveCount(1);
    const g = await page.evaluate(() => {
      const p = document.querySelector('[data-testid=scenario-prompt]') as HTMLElement;
      const sub = document.querySelector('.sub') as HTMLElement;
      const first = p.firstElementChild!.getBoundingClientRect().left - p.getBoundingClientRect().left;
      const subPad = parseFloat(getComputedStyle(sub).paddingLeft);
      return { first, subPad, fs: parseFloat(getComputedStyle(p).fontSize), btn: parseFloat(getComputedStyle(p.querySelector('button')!).fontSize) };
    });
    expect(g.first).toBeCloseTo(g.subPad, 0);
    expect(g.fs).toBeGreaterThanOrEqual(px);
    expect(g.btn).toBeGreaterThanOrEqual(px);
    await page.getByTestId('scenario-prompt').getByRole('button').nth(1).click();
    await expect(page.locator('.head .tpl-wrap')).toHaveCount(2);
  });
}

test('listen: three subtitle lines, and a «…» in the gutter while the history is scrolled', async ({ page }) => {
  await open(page, 'scenario=listen', 18);
  await page.evaluate(() => {
    const s = (window as unknown as W).__ovStore;
    s.reset();
    for (let i = 1; i <= 6; i++) s.applyStt({ stream: 'system', utt: i, rev: 0, kind: 'final', text: `Давайте посмотрим на итоги третьего квартала, номер ${i}. Выручка выросла на 18% к прошлому кварталу.`, lang: null, t_start_ns: 0, t_audio_end_ns: 0, t_emit_ns: 0 });
  });
  await page.waitForTimeout(200);
  const g = await page.evaluate(() => {
    const sub = document.querySelector('[data-testid=sub]') as HTMLElement;
    const hist = document.querySelector('.sub .hist') as HTMLElement;
    return { h: sub.getBoundingClientRect().height, histH: hist.clientHeight, cut: sub.hasAttribute('data-cut'), marker: getComputedStyle(sub, '::before').content };
  });
  expect(g.h).toBe(76);
  expect(g.histH).toBeGreaterThanOrEqual(58);
  expect(g.cut).toBe(true);
  expect(g.marker).toContain('…');
});

test('slow answer: the text keeps a gap above the «Отменить ответ» bar (18px)', async ({ page }) => {
  await open(page, 'mode=interactive&scenario=assist', 18);
  await page.evaluate(() => {
    const s = (window as unknown as W).__ovStore;
    s.applyLlm({ type: 'start', req_id: 'g', qa_id: 'q-g' as never });
    s.backdateAsk(20000);
  });
  await page.waitForTimeout(400);
  const g = await page.evaluate(() => {
    const t = document.querySelector('.bt .empty')!;
    const range = document.createRange();
    range.selectNodeContents(t);
    const rects = [...range.getClientRects()];
    const textBottom = Math.max(...rects.map((r) => r.bottom));
    const bar = document.querySelector('[data-testid=ans-cancel]')!.getBoundingClientRect();
    return { gap: bar.top - textBottom, lines: rects.length >= 2 };
  });
  expect(g.lines).toBe(true);
  expect(g.gap).toBeGreaterThanOrEqual(4);
});

test('generic error: «Повторить» asks again, the short detail is shown muted; other errors have no retry', async ({ page }) => {
  await open(page, 'mode=interactive&scenario=assist', 14);
  const fail = (code: string, detail: string | null) =>
    page.evaluate(([code, detail]) => {
      const s = (window as unknown as W).__ovStore;
      s.applyLlm({ type: 'start', req_id: 'e' + code, qa_id: 'q' as never });
      s.applyLlm({ type: 'error', req_id: 'e' + code, error: { code, params: {}, detail } as never });
    }, [code, detail] as const);
  await fail('provider_blocked', null);
  await expect(page.getByTestId('ans-retry')).toHaveCount(0);
  await fail('generic', 'HTTP 500');
  await expect(page.getByTestId('ans-retry')).toHaveText('Повторить');
  await expect(page.getByTestId('ans-err-detail')).toHaveText('HTTP 500');
  const c = await page.evaluate(() => {
    const d = getComputedStyle(document.querySelector('[data-testid=ans-err-detail]')!);
    const e = getComputedStyle(document.querySelector('.ans .err')!);
    return { dim: d.color !== e.color || parseFloat(d.fontSize) < parseFloat(e.fontSize) };
  });
  expect(c.dim).toBe(true);
  await page.getByTestId('ans-retry').click();
  await expect(page.getByTestId('ans-cancel')).toBeVisible();
  await expect(page.getByTestId('ans-retry')).toHaveCount(0);
});

test('audio-lost notice is amber like the badge and stays while a toast shows', async ({ page }) => {
  await open(page, 'scenario=assist', 14);
  await page.evaluate(() => ((window as unknown as W).__ovStore.audioLost = true));
  await page.evaluate('window.__ovStore.toast = "x"');
  const amber = await page.getByTestId('audio-lost').evaluate((e) => getComputedStyle(e).borderTopColor);
  const [r, g, b] = amber.match(/\d+/g)!.map(Number);
  expect(r).toBeGreaterThan(200);
  expect(g).toBeGreaterThan(120);
  expect(g).toBeLessThan(200);
  expect(b).toBeLessThan(80);
});

test('hints and toasts scale with the text size; the long hold-degraded warning wraps instead of overflowing', async ({ page }) => {
  const sizes: number[] = [];
  for (const px of PX) {
    await open(page, 'scenario=assist', px);
    sizes.push(await page.locator('.hints.r2 .lbl').first().evaluate((e) => parseFloat(getComputedStyle(e).fontSize)));
  }
  expect(sizes[0]).toBe(11);
  expect(sizes[1]).toBeGreaterThanOrEqual(15);
  await open(page, 'scenario=assist', 18);
  await page.evaluate(() => ((window as unknown as W).__ovStore.holdDegraded = true));
  const g = await page.getByTestId('hold-degraded').evaluate((e) => {
    const r = e.getBoundingClientRect();
    const ov = document.querySelector('.ov')!.getBoundingClientRect();
    return { lines: Math.round(r.height / parseFloat(getComputedStyle(e).lineHeight)), inside: r.right <= ov.right - 12 && r.bottom <= ov.bottom };
  });
  expect(g.lines).toBe(2);
  expect(g.inside).toBe(true);
});

for (const bg of ['dark', 'light', 'color'] as const) {
  test(`contrast: breadcrumb, «Мой ответ» placeholder and hints reach WCAG AA (${bg})`, async ({ page }) => {
    await page.goto(`/overlay.html?still=1&expose=1&t=60&bare=1&bg=${bg}&lang=ru&scenario=assist&my=before_first_ask`);
    await page.waitForSelector('.ov');
    await page.waitForTimeout(250);
    const bad = (await measureContrast(page, '.frame', ['.bar'])).filter((x) => x.ratio < 4.5).map((x) => `${x.sel} "${x.text}" ${x.ratio}:1`);
    expect(bad).toEqual([]);
  });
}

for (const px of PX) {
  test(`subtitle chips «Я» and «СИСТЕМА» have the same height and sit on one baseline (${px}px)`, async ({ page }) => {
    await open(page, 'scenario=assist', px);
    await page.evaluate(() => {
      const s = (window as unknown as W).__ovStore;
      s.reset();
      s.applyStt({ stream: 'system', utt: 1, rev: 0, kind: 'final', text: 'Вопрос', lang: null, t_start_ns: 0, t_audio_end_ns: 0, t_emit_ns: 0 });
      s.applyStt({ stream: 'me', utt: 2, rev: 0, kind: 'final', text: 'Ответ', lang: null, t_start_ns: 0, t_audio_end_ns: 0, t_emit_ns: 0 });
    });
    const g = await page.evaluate(() => {
      const one = (sel: string) => {
        const c = document.querySelector(sel)!;
        const line = c.parentElement!.getBoundingClientRect();
        const r = c.getBoundingClientRect();
        return { h: r.height, off: r.top - line.top };
      };
      return { me: one('.sub .spk.me'), sys: one('.sub .spk.sys') };
    });
    expect(g.me.h).toBe(g.sys.h);
    expect(g.me.off).toBeCloseTo(g.sys.off, 0);
  });
}

test('«Мой ответ» clamps to two lines in every state, the limit notice joins the title row', async ({ page }) => {
  const long = 'Я заранее подготовил ответ: ставка пять процентов, скидка действует до конца квартала, срок оплаты тридцать дней после приёмки, штраф ноль целых одна десятая процента в день.';
  const clamps: string[] = [];
  for (const state of ['listening', 'limit', 'closed', 'paused']) {
    await open(page, `scenario=assist&mode=interactive&my=${state}&myText=${encodeURIComponent(long)}`, 18);
    clamps.push(await page.locator('.my .tx').evaluate((e) => getComputedStyle(e).webkitLineClamp));
  }
  expect(new Set(clamps)).toEqual(new Set(['2']));
  await open(page, `scenario=assist&my=limit&myText=${encodeURIComponent(long)}`, 18);
  const g = await page.evaluate(() => {
    const note = document.querySelector('.my .limit-note')!.getBoundingClientRect();
    const title = document.querySelector('.my .t')!.getBoundingClientRect();
    const tx = document.querySelector('.my .tx')!.getBoundingClientRect();
    return { sameRow: Math.abs(note.top - title.top) < 4, above: note.bottom <= tx.top + 1 };
  });
  expect(g).toEqual({ sameRow: true, above: true });
});

for (const px of PX) {
  test(`hints: the Listen key hints are never cut at the window edge, they wrap (${px}px)`, async ({ page }) => {
    await open(page, 'scenario=listen', px);
    const g = await page.evaluate(() => {
      const ov = document.querySelector('.ov')!.getBoundingClientRect();
      const items = [...document.querySelectorAll<HTMLElement>('.foot .hints:not(.r2) > span')];
      return { n: items.length, cut: items.filter((e) => e.getBoundingClientRect().right > ov.right - 12 || [...e.querySelectorAll<HTMLElement>('.lbl')].some((l) => l.scrollWidth > l.clientWidth + 0.5)).length };
    });
    expect(g.n).toBeGreaterThan(4);
    expect(g.cut).toBe(0);
  });
}

test('an answer keeps its line breaks and list items on their own lines', async ({ page }) => {
  await open(page, 'mode=interactive&scenario=assist', 14);
  await answer(page, '\n\nСрок 30 дней.\n\n- Предоплата **40%**\n- Штраф 0,1%\n\n', { sources: true });
  const lines = await page.getByTestId('ans-body').evaluate((e) => (e.querySelector('.bt') as HTMLElement).innerText.split('\n').map((l) => l.trim()));
  expect(lines).toEqual(['Срок 30 дней.', '', '- Предоплата 40%', '- Штраф 0,1%']);
});

for (const [width, height] of [[440, 300], [600, 384]] as const) {
  for (const lang of LANGS) {
    test(`AI-down notice sits beside the audio notice and covers neither the answer nor the input (${width}x${height}, ${lang})`, async ({ page }) => {
      await page.setViewportSize({ width, height });
      await open(page, 'mode=interactive&scenario=assist', 14, lang);
      await answer(page, LONG);
      await page.evaluate(() => {
        const s: OverlayStore = Reflect.get(window, '__ovStore');
        s.audioLost = true;
        s.aiIssue = 'key';
      });
      await expect(page.getByTestId('ai-down')).toBeVisible();
      await expect(page.getByTestId('audio-lost')).toBeVisible();
      const overlaps = () => page.evaluate(() => {
        const box = (s: string) => document.querySelector(s)!.getBoundingClientRect();
        const ov = box('.ov');
        const hit = (a: DOMRect, b: DOMRect) => a.left < b.right - 0.5 && b.left < a.right - 0.5 && a.top < b.bottom - 0.5 && b.top < a.bottom - 0.5;
        const notice = box('[data-testid=ai-down]');
        const bad = ['.sub', '.ans .body', '.my', '[data-testid=audio-lost]', 'input, textarea'].filter((s) => hit(notice, box(s)));
        if (notice.bottom > ov.bottom || notice.right > ov.right) bad.push('outside');
        if (box('.ans .body').height < 20) bad.push('answer squeezed');
        return bad;
      });
      await expect.poll(overlaps).toEqual([]);
      await page.evaluate(() => Reflect.set(Reflect.get(window, '__ovStore'), 'aiIssue', null));
      await expect(page.getByTestId('ai-down')).toHaveCount(0);
    });
  }
}
