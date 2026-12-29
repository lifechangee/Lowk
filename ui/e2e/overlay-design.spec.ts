import { expect, test, type Page } from '@playwright/test';
import type { OverlayStore } from '../src/overlay/store.svelte';
import { ot } from '../src/overlay/i18n';
import type { SourceRef } from '../src/lib/ipc/bindings';
import { measureContrast } from './lib/contrast';
import { rects } from './lib/rects';
import { screenFromClient } from './lib/screen';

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

const PX = [14, 18] as const;
const LANGS = ['ru', 'en'] as const;

async function open(page: Page, q: string, px: number, lang: 'ru' | 'en' = 'ru') {
  await page.goto(`/overlay.html?${q}&still=1&expose=1&t=60&bare=1&bg=dark&lang=${lang}`);
  await page.waitForSelector('.ov');
  await page.evaluate((px) => {
    const s = (Reflect.get(window, '__ovStore') as OverlayStore);
    s.fontPx = px;
    s.layout = { bottom: false, limit: window.innerHeight, own: window.innerHeight, height: window.innerHeight, above: 0, inset: 0 };
  }, px);
}

async function answer(page: Page, text: string, opts: { done?: boolean; sources?: boolean; images?: number; cancel?: boolean } = {}) {
  await page.evaluate(
    ({ text, refs, o }) => {
      const s = (Reflect.get(window, '__ovStore') as OverlayStore);
      s.applyLlm({ type: 'start', req_id: 'g', qa_id: 'q-g' as never });
      if (o.images) s.applyLlm({ type: 'meta', req_id: 'g', model: 'deepseek/deepseek-v4.1-flash', images: o.images } as never);
      if (o.sources) s.applyLlm({ type: 'sources', req_id: 'g', sources: refs, withheld: 0, unsearched: false });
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
    test(`header: with everything shown at once the words give way, the style name stays whole (${lang} ${px}px)`, async ({ page }) => {
      await open(page, 'mode=interactive&capvis=1&scenario=assist', px, lang);
      await page.evaluate(() => {
        const s = (Reflect.get(window, '__ovStore') as OverlayStore);
        s.micAuto = true;
        s.sttBehind = 12;
        s.setQueue(2, []);
      });
      await expect(page.getByTestId('stt-ping')).toBeVisible();
      await page.waitForTimeout(200);
      const h = await page.evaluate(() => {
        const head = document.querySelector('.head')!.getBoundingClientRect();
        const kids = [...document.querySelectorAll('.head > *, .head .ev > *')].filter((e) => !e.matches('.sp, .ev')).map((e) => e.getBoundingClientRect()).filter((r) => r.width);
        const lbl = document.querySelector<HTMLElement>('.head .tpl .lbl')!;
        const eye = document.querySelector<HTMLElement>('[data-testid=ov-capture-badge]')!;
        return {
          over: lbl.scrollWidth > lbl.clientWidth + 0.5,
          tpl: document.querySelector('.head .tpl')!.getBoundingClientRect().width,
          outside: kids.filter((r) => r.left < head.left - 0.5 || r.right > head.right - 15).length,
          overlap: kids.filter((a, i) => kids.some((b, j) => j > i && a.left < b.right - 0.5 && b.left < a.right - 0.5)).length,
          eye: eye.getBoundingClientRect().width,
          aria: eye.getAttribute('aria-label'),
          count: document.querySelector('.head .shots .lbl')!.textContent,
          behind: document.querySelector('[data-testid=stt-ping]')!.textContent,
        };
      });
      expect(h.over, 'style name ellipsized').toBe(false);
      expect(h.tpl).toBeGreaterThanOrEqual(144);
      expect(h.tpl).toBeLessThanOrEqual(152);
      expect(h.outside).toBe(0);
      expect(h.overlap).toBe(0);
      expect(h.eye).toBe(28);
      expect(h.aria).toContain(lang === 'ru' ? 'Виден всем' : 'Visible to all');
      expect(h.count).toBe('×2');
      expect(h.behind).toContain('12');
    });
  }
}

test('header: with room to spare the badge shows its full text (measured, not a breakpoint)', async ({ page }) => {
  await page.setViewportSize({ width: 900, height: 384 });
  await open(page, 'mode=interactive&capvis=1&scenario=assist', 14, 'ru');
  const badge = page.getByTestId('ov-capture-badge');
  await expect(badge.locator('.cv')).toBeVisible();
  expect((await badge.boundingBox())!.width).toBeGreaterThan(90);
  await page.evaluate(() => ((Reflect.get(window, '__ovStore') as OverlayStore).sttBehind = 120));
  await page.setViewportSize({ width: 560, height: 384 });
  await expect(badge.locator('.cv')).toBeHidden();
  expect((await badge.boundingBox())!.width).toBe(28);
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
  const opened = await page.evaluate(() => (Reflect.get(window, '__ovOpened') as SourceRef[]).map((s) => s.title));
  expect(opened).toEqual(['Договор поставки с Acme Corp']);
  const chips = await page.getByTestId('ans-srcs').locator('button').allTextContents();
  for (const n of [1, 2, 3, 4, 5]) expect(chips.some((c) => c.startsWith(`${n} ·`) || c.startsWith(`${n}.`) || c.includes(String(n)))).toBe(true);
});

for (const px of PX) {
  test(`done: a long answer is parked at its START, «More» never covers text (${px}px)`, async ({ page }) => {
    await open(page, 'mode=interactive&scenario=assist', px);
    await answer(page, `${LONG}\n\n${LONG}`, { sources: true });
    const g = await page.getByTestId('ans-body').evaluate((body) => {
      const bt = body.querySelector('.bt')!;
      const range = document.createRange();
      range.selectNodeContents(bt);
      const rects = [...range.getClientRects()].filter((r) => r.width > 1);
      const b = body.getBoundingClientRect();
      const first = rects.reduce((a, r) => (r.top < a.top ? r : a), rects[0]!);
      const more = document.querySelector('[data-testid=ans-more]')?.getBoundingClientRect();
      const overlap = more ? rects.filter((r) => r.top < b.bottom).some((r) => !(more.right <= r.left || more.left >= r.right || more.bottom <= r.top || more.top >= Math.min(r.bottom, b.bottom))) : null;
      return { top: body.scrollTop, over: body.scrollHeight > body.clientHeight, firstTop: first.top - b.top, line: parseFloat(getComputedStyle(body).lineHeight), more: !!more, overlap };
    });
    expect(g.over).toBe(true);
    expect(g.top).toBe(0);
    expect(g.firstTop).toBeGreaterThanOrEqual(-0.5);
    expect(g.firstTop).toBeLessThan(g.line);
    expect(g.more).toBe(true);
    expect(g.overlap).toBe(false);
    const body = page.getByTestId('ans-body');
    const fade = () => body.evaluate((e) => getComputedStyle(e).maskImage || getComputedStyle(e).webkitMaskImage);
    expect(await fade()).toContain('gradient');
    await body.evaluate((e) => { e.scrollTop = e.scrollHeight; });
    await expect.poll(fade).toBe('none');
  });
}

test('done: a reader who scrolled during the stream keeps their position', async ({ page }) => {
  await open(page, 'mode=interactive&scenario=assist', 14);
  await answer(page, `${LONG}\n\n${LONG}`, { done: false });
  const body = page.getByTestId('ans-body');
  await body.evaluate((e) => { e.scrollTop = 40; });
  await page.waitForTimeout(120);
  await page.evaluate(() => (Reflect.get(window, '__ovStore') as OverlayStore).applyLlm({ type: 'done', req_id: 'g', truncated: false, usage: null }));
  await page.waitForTimeout(300);
  expect(await body.evaluate((e) => e.scrollTop)).toBe(40);
});

test('done: a new ask starts over (parked at the start again, not stuck on the old position)', async ({ page }) => {
  await open(page, 'mode=interactive&scenario=assist', 14);
  await answer(page, `${LONG}\n\n${LONG}`);
  const body = page.getByTestId('ans-body');
  await body.evaluate((e) => { e.scrollTop = 60; });
  expect(await body.evaluate((e) => e.scrollTop)).toBe(60);
  await page.waitForTimeout(100);
  await page.evaluate(({ t }) => {
    const s = (Reflect.get(window, '__ovStore') as OverlayStore);
    s.applyLlm({ type: 'start', req_id: 'g2', qa_id: 'q2' as never });
    s.applyLlm({ type: 'delta', req_id: 'g2', seq: 0, text: t });
    s.applyLlm({ type: 'done', req_id: 'g2', truncated: false, usage: null });
  }, { t: LONG });
  await page.waitForTimeout(300);
  expect(await body.evaluate((e) => e.scrollTop)).toBe(0);
});

for (const px of PX) {
  test(`footer: Copy is whole under the answer, on one row with «Ответ отменён», nothing overlaps (${px}px)`, async ({ page }) => {
    await open(page, 'mode=interactive&scenario=assist', px);
    await answer(page, LONG.slice(0, 140), { cancel: true });
    await expect(page.locator('.ans .st')).toHaveText('Ответ отменён');
    const g = await page.evaluate(() => {
      const r = (s: string) => document.querySelector(s)!.getBoundingClientRect();
      const c = r('[data-testid=ans-copy]');
      const n = r('.ans .st');
      const a = r('.ans');
      return { inAnswer: c.top >= r('[data-testid=ans-body]').bottom - 0.5 && c.bottom <= a.bottom + 0.5 && n.bottom <= a.bottom + 0.5, apart: c.right <= n.left, sameRow: Math.abs((c.top + c.bottom) / 2 - (n.top + n.bottom) / 2) <= 3, clearOfInput: a.bottom <= r('.inp').top + 0.5 };
    });
    expect(g).toEqual({ inAnswer: true, apart: true, sameRow: true, clearOfInput: true });
  });

  test(`footer: a short finished answer shows Copy whole without any scrolling (${px}px)`, async ({ page }) => {
    await open(page, 'mode=interactive&scenario=assist', px);
    await answer(page, SHORT, { images: 2 });
    await expect(page.getByTestId('ans-copy')).toBeInViewport({ ratio: 1 });
    await expect(page.getByTestId('ans-images')).toBeInViewport({ ratio: 1 });
    expect(await page.getByTestId('ans-body').evaluate((e) => e.scrollHeight - e.clientHeight)).toBeLessThanOrEqual(0);
  });
}

for (const lang of LANGS) {
  for (const px of PX) {
    test(`budget: the densest layout keeps >= 4 answer lines above the input (${lang} ${px}px)`, async ({ page }) => {
      await open(page, 'mode=interactive&capvis=1&scenario=assist', px, lang);
      await page.evaluate(() => (Reflect.get(window, '__ovStore') as OverlayStore).setQueue(2, []));
      await answer(page, LONG, { sources: true, images: 2 });
      const lines = await page.getByTestId('ans-body').evaluate((e) => e.clientHeight / parseFloat(getComputedStyle(e).lineHeight));
      expect(lines).toBeGreaterThanOrEqual(4 - 0.05);
      await expect(page.locator('.inp input')).toBeInViewport({ ratio: 1 });
      await expect(page.locator('.foot')).toBeInViewport({ ratio: 1 });
    });
  }
}

test('resize handles: bottom edge and corner exist while clickable, never while click-through, and report pointer deltas', async ({ page }) => {
  await screenFromClient(page);
  await open(page, 'mode=passive&scenario=assist', 14);
  await expect(page.getByTestId('ov-resize')).toHaveCount(0);
  await page.evaluate(() => (Reflect.get(window, '__ovStore') as OverlayStore).setMode('interactive'));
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
  const calls = await page.evaluate(() => (Reflect.get(window, '__ovResize') as string[]));
  expect(calls[0]).toMatch(/^start [0-9]+$/);
  expect(calls.at(-1)).toBe('end');
  const last = calls.filter((c) => c.startsWith('to')).at(-1)!.split(' ').map(Number);
  expect(last[1]).toBe(0);
  expect(Math.abs(last[2]!)).toBeGreaterThan(30);
  await page.evaluate(() => Reflect.set(window, '__ovResize', []));
  const cb = (await corner.boundingBox())!;
  await page.mouse.move(cb.x + cb.width - 5, cb.y + cb.height - 5);
  await page.mouse.down();
  await page.mouse.move(cb.x + cb.width - 5 + 20, cb.y + cb.height - 5 + 10, { steps: 2 });
  await page.mouse.up();
  const cc = (await page.evaluate(() => (Reflect.get(window, '__ovResize') as string[]))).filter((c) => c.startsWith('to')).at(-1)!.split(' ').map(Number);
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

test('listen: the subtitle area holds three lines', async ({ page }) => {
  await open(page, 'scenario=listen', 18);
  await page.evaluate(() => {
    const s = (Reflect.get(window, '__ovStore') as OverlayStore);
    s.reset();
    for (let i = 1; i <= 6; i++) s.applyStt({ stream: 'system', utt: i, rev: 0, kind: 'final', text: `Давайте посмотрим на итоги третьего квартала, номер ${i}. Выручка выросла на 18% к прошлому кварталу.`, lang: null, t_start_ns: 0, t_audio_end_ns: 0, t_emit_ns: 0 });
  });
  await page.waitForTimeout(200);
  const g = await page.evaluate(() => {
    const sub = document.querySelector('[data-testid=sub]') as HTMLElement;
    const hist = document.querySelector('.sub .hist') as HTMLElement;
    return { h: sub.getBoundingClientRect().height, lines: hist.clientHeight / parseFloat(getComputedStyle(hist.querySelector('.ln')!).lineHeight) };
  });
  expect(g.h).toBe(3 * 24 + 16);
  expect(g.lines).toBeCloseTo(3, 0);
});

test('slow answer: the text keeps a gap above «Отменить» (18px)', async ({ page }) => {
  await open(page, 'mode=interactive&scenario=assist', 18);
  await page.evaluate(() => {
    const s = (Reflect.get(window, '__ovStore') as OverlayStore);
    s.reset();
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
    return { gap: bar.top - textBottom };
  });
  expect(g.gap).toBeGreaterThanOrEqual(4);
});

test('generic error: «Повторить» asks again and no technical detail is shown; a blocked provider offers settings instead', async ({ page }) => {
  await open(page, 'mode=interactive&scenario=assist', 14);
  await page.evaluate(() => (Reflect.get(window, '__ovStore') as OverlayStore).reset());
  const fail = (code: string, detail: string | null) =>
    page.evaluate(([code, detail]) => {
      const s = (Reflect.get(window, '__ovStore') as OverlayStore);
      s.applyLlm({ type: 'start', req_id: 'e' + code, qa_id: 'q' as never });
      s.applyLlm({ type: 'error', req_id: 'e' + code, error: { code, params: {}, detail } as never });
    }, [code, detail] as const);
  await fail('provider_blocked', null);
  await expect(page.getByTestId('ans-problem')).toContainText('нужен VPN или прокси');
  await expect(page.getByTestId('ans-retry')).toHaveCount(0);
  await page.getByTestId('open-settings').click();
  expect(await page.evaluate(() => Reflect.get(window, '__ovSettings'))).toEqual(['network']);
  await fail('generic', 'HTTP 500');
  await expect(page.getByTestId('ans-problem')).toHaveText('Не удалось получить ответ');
  await expect(page.locator('.ov')).not.toContainText('HTTP 500');
  await expect(page.getByTestId('ans-retry')).toHaveText('Повторить');
  await page.getByTestId('ans-retry').click();
  await expect(page.getByTestId('ans-cancel')).toBeVisible();
  await expect(page.getByTestId('ans-retry')).toHaveCount(0);
});

test('audio-lost line is amber like the badge and stays while a notice shows above it', async ({ page }) => {
  await open(page, 'scenario=assist', 14);
  await page.evaluate(() => {
    const s = (Reflect.get(window, '__ovStore') as OverlayStore);
    s.audioLost = true;
    s.say('x');
  });
  await expect(page.getByTestId('note')).toBeVisible();
  const line = page.getByTestId('audio-lost').locator('.toast');
  await expect(line).toBeVisible();
  const amber = await line.evaluate((e) => getComputedStyle(e).backgroundColor);
  expect(amber).toBe('rgba(245, 165, 36, 0.2)');
  const [note, lost] = await rects(page, '[data-testid=note]', '[data-testid=audio-lost]');
  expect(note!.y).toBeLessThan(lost!.y);
});

test('hints scale with the text size; the long hold-degraded warning stays whole inside the window', async ({ page }) => {
  const sizes: number[] = [];
  for (const px of PX) {
    await open(page, 'scenario=assist', px);
    sizes.push(await page.locator('.hints.keys .lbl').first().evaluate((e) => parseFloat(getComputedStyle(e).fontSize)));
  }
  expect(sizes).toEqual([11, 15]);
  await page.evaluate(() => ((Reflect.get(window, '__ovStore') as OverlayStore).holdDegraded = true));
  const g = await page.getByTestId('hold-degraded').evaluate((e) => {
    const t = e.querySelector<HTMLElement>('.toast')!;
    const b = e.querySelector('button')!.getBoundingClientRect();
    const r = t.getBoundingClientRect();
    const ov = document.querySelector('.ov')!.getBoundingClientRect();
    return { clipped: t.scrollWidth > t.clientWidth + 0.5, inside: r.right <= b.left + 0.5 && b.right <= ov.right - 12 && r.bottom <= ov.bottom };
  });
  expect(g).toEqual({ clipped: false, inside: true });
});

for (const bg of ['dark', 'light', 'color'] as const) {
  test(`contrast: header, subtitles, answer and hints reach WCAG AA (${bg})`, async ({ page }) => {
    await page.goto(`/overlay.html?still=1&expose=1&t=60&bare=1&bg=${bg}&lang=ru&scenario=assist`);
    await page.waitForSelector('.ov');
    await page.waitForTimeout(250);
    const bad = (await measureContrast(page, '.frame', ['.bar'])).filter((x) => x.ratio < 4.5).map((x) => `${x.sel} "${x.text}" ${x.ratio}:1`);
    expect(bad).toEqual([]);
  });
}

for (const px of PX) {
  test(`subtitle labels «Вы» and «Звонок» have the same height and sit on one baseline (${px}px)`, async ({ page }) => {
    await open(page, 'scenario=assist', px);
    await page.evaluate(() => {
      const s = (Reflect.get(window, '__ovStore') as OverlayStore);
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

for (const px of PX) {
  test(`hints: the Listen key hints are never cut at the window edge, they wrap (${px}px)`, async ({ page }) => {
    await open(page, 'scenario=listen', px);
    const g = await page.evaluate(() => {
      const ov = document.querySelector('.ov')!.getBoundingClientRect();
      const row = document.querySelector('.foot .hints.keys')!.getBoundingClientRect();
      const items = [...document.querySelectorAll<HTMLElement>('.foot .hints.keys > span')];
      return { n: items.length, cut: items.filter((e) => e.getBoundingClientRect().right > ov.right - 12 || e.getBoundingClientRect().bottom > row.bottom + 0.5 || [...e.querySelectorAll<HTMLElement>('.lbl')].some((l) => l.scrollWidth > l.clientWidth + 0.5)).length };
    });
    expect(g.n).toBeGreaterThan(4);
    expect(g.cut).toBe(0);
  });
}

const ROWS = [
  ['assist', 'passive', ['клик', 'двигать', 'ответ', 'дополни', 'скриншот', 'текст']],
  ['run', 'passive', ['клик', 'двигать', 'ответ', 'дополни', 'скриншот', 'текст']],
  ['listen', 'passive', ['клик', 'двигать', 'ответ', 'момент', 'скриншот', 'текст']],
  ['assist', 'interactive', ['двигать', 'ответ', 'дополни', 'скриншот']],
] as const;
for (const [scenario, mode, row] of ROWS) {
  test(`hints: the key row of ${scenario}, ${mode}`, async ({ page }) => {
    await open(page, `scenario=${scenario}&mode=${mode}`, 14);
    await page.evaluate(() => {
      const s = Reflect.get(window, '__ovStore') as OverlayStore;
      s.keysOverride = { ...s.keys, pin: 'Ctrl+Shift+P', recap: 'Ctrl+Shift+M' };
    });
    await expect(page.locator('.foot .hints.keys .lbl')).toHaveText([...row]);
  });
}

test('an answer keeps its line breaks and list items on their own lines', async ({ page }) => {
  await open(page, 'mode=interactive&scenario=assist', 14);
  await answer(page, '\n\nСрок 30 дней.\n\n- Предоплата **40%**\n- Штраф 0,1%\n\n', { sources: true });
  const text = page.getByTestId('ans-body').locator('.bt');
  await expect(text.locator('.p')).toHaveText(['Срок 30 дней.']);
  await expect(text.locator('.li')).toHaveText(['Предоплата 40%', 'Штраф 0,1%']);
  expect(await text.locator('.li').evaluateAll((els) => els.map((e) => e.getAttribute('data-m')))).toEqual(['•', '•']);
  const tops = await text.locator('.p, .li').evaluateAll((els) => els.map((e) => ({ t: e.getBoundingClientRect().top, b: e.getBoundingClientRect().bottom })));
  for (let i = 1; i < tops.length; i++) expect(tops[i]!.t).toBeGreaterThanOrEqual(tops[i - 1]!.b);
});

for (const [width, height] of [[560, 300], [600, 384]] as const) {
  for (const lang of LANGS) {
    test(`AI-down line sits beside the audio line and covers neither the answer nor the input (${width}x${height}, ${lang})`, async ({ page }) => {
      await page.setViewportSize({ width, height });
      await open(page, 'mode=interactive&scenario=assist', 14, lang);
      await answer(page, LONG);
      await page.evaluate(() => {
        const s: OverlayStore = Reflect.get(window, '__ovStore');
        s.audioLost = true;
        s.aiIssue = 'key';
      });
      await expect(page.getByTestId('answer')).toBeVisible();
      await expect(page.getByTestId('audio-lost')).toBeVisible();
      const overlaps = () => page.evaluate(() => {
        const box = (s: string) => document.querySelector(s)!.getBoundingClientRect();
        const ov = box('.ov');
        const hit = (a: DOMRect, b: DOMRect) => a.left < b.right - 0.5 && b.left < a.right - 0.5 && a.top < b.bottom - 0.5 && b.top < a.bottom - 0.5;
        const notice = box('[data-testid=answer]');
        const bad = ['.sub', '.ans .body', '[data-testid=audio-lost]', 'input'].filter((s) => hit(notice, box(s)));
        if (notice.bottom > ov.bottom || notice.right > ov.right) bad.push('outside');
        if (box('.ans .body').height < 20) bad.push('answer squeezed');
        return bad;
      });
      await expect.poll(overlaps).toEqual([]);
      await page.evaluate(() => Reflect.set(Reflect.get(window, '__ovStore'), 'aiIssue', null));
      await expect(page.getByTestId('answer')).toHaveCount(0);
    });
  }
}

test('the panel grows to hold a long answer, stays within the limit and comes back for a short one', async ({ page }) => {
  await page.setViewportSize({ width: 600, height: 800 });
  await open(page, 'mode=passive&scenario=assist', 14);
  await page.evaluate(() => ((Reflect.get(window, '__ovStore') as OverlayStore).layout = { bottom: false, limit: 664, own: null, height: 384, above: 0, inset: 0 }));
  const height = () => page.locator('.ov').evaluate((e) => e.getBoundingClientRect().height);
  await answer(page, SHORT);
  await expect.poll(height).toBeLessThan(384);
  const low = await height();
  expect(low).toBeGreaterThanOrEqual(240);
  const next = (req: string, text: string) =>
    page.evaluate(([req, text]) => {
      const s = (Reflect.get(window, '__ovStore') as OverlayStore);
      s.applyLlm({ type: 'start', req_id: req!, qa_id: req as never });
      s.applyLlm({ type: 'delta', req_id: req!, seq: 0, text: text! });
      s.applyLlm({ type: 'done', req_id: req!, truncated: false, usage: null });
    }, [req, text]);
  await next('long', `${LONG}\n\n${LONG}\n\n${LONG}`);
  await expect.poll(height).toBe(664);
  await expect(page.getByTestId('ans-more')).toHaveText('Ещё ↓');
  await next('short', SHORT);
  await expect.poll(height).toBe(low);
  await expect(page.getByTestId('ans-more')).toHaveCount(0);
});

for (const bottom of [false, true]) {
  test(`in a window that keeps its size the panel stays at its own edge (${bottom ? 'bottom' : 'top'})`, async ({ page }) => {
    await page.setViewportSize({ width: 600, height: 900 });
    await open(page, 'mode=interactive&scenario=assist', 14);
    await page.evaluate((bottom) => ((Reflect.get(window, '__ovStore') as OverlayStore).layout = { bottom, limit: 664, own: null, height: 384, above: 0, inset: 100 }), bottom);
    const box = () => page.locator('.ov').evaluate((e) => { const b = e.getBoundingClientRect(); return { top: b.top, bottom: b.bottom, height: b.height }; });
    const edge = async () => (bottom ? (await box()).bottom : (await box()).top);
    const at = bottom ? 800 : 100;
    await answer(page, `${LONG}\n\n${LONG}\n\n${LONG}`);
    await expect.poll(async () => (await box()).height).toBe(664);
    expect(await edge()).toBe(at);
    const bar = (await page.getByTestId('ov-resize').boundingBox())!;
    await page.mouse.move(bar.x + 100, bar.y + bar.height / 2);
    await page.mouse.down();
    await page.evaluate(() => {
      const s = Reflect.get(window, '__ovStore') as OverlayStore;
      s.layout = { ...s.layout!, height: 500, revision: s.layout!.revision + 1 };
    });
    await expect.poll(async () => (await box()).height).toBe(500);
    expect(await edge()).toBe(at);
    await page.mouse.up();
  });
}

test('«Ещё ↓» scrolls one step per click and leaves when nothing is below', async ({ page }) => {
  await open(page, 'mode=interactive&scenario=assist', 14);
  await answer(page, `${LONG}\n\n${LONG}`);
  const body = page.getByTestId('ans-body');
  const more = page.getByTestId('ans-more');
  await expect(more).toHaveText('Ещё ↓');
  await more.click();
  await expect.poll(() => body.evaluate((e) => e.scrollTop)).toBeGreaterThan(0);
  expect(await body.evaluate((e) => e.scrollTop)).toBeLessThanOrEqual(120);
  await expect(async () => {
    if (await more.count()) await more.click({ timeout: 500 });
    await expect(more).toHaveCount(0, { timeout: 300 });
  }).toPass();
  expect(await body.evaluate((e) => e.scrollHeight - e.clientHeight - e.scrollTop)).toBeLessThanOrEqual(4);
});

test('reading aloud shrinks to a few lines; «Весь ответ» opens it and «Свернуть» closes it', async ({ page }) => {
  await page.setViewportSize({ width: 600, height: 800 });
  await open(page, 'mode=interactive&scenario=assist', 14);
  await page.evaluate(() => ((Reflect.get(window, '__ovStore') as OverlayStore).layout = { bottom: false, limit: 664, own: null, height: 384, above: 0, inset: 0 }));
  await answer(page, `${LONG}\n\n${LONG}`);
  const height = () => page.locator('.ov').evaluate((e) => e.getBoundingClientRect().height);
  const full = await height();
  await page.evaluate(() => ((Reflect.get(window, '__ovStore') as OverlayStore).said = 1));
  const more = page.getByTestId('ans-more');
  await expect(more).toHaveText('Весь ответ');
  await expect.poll(height).toBeLessThan(full);
  const short = await height();
  await expect(page.locator('.ans .s.cur')).toBeInViewport({ ratio: 1 });
  await more.click();
  await expect(more).toHaveText('Свернуть');
  await expect.poll(height).toBe(full);
  await more.click();
  await expect.poll(height).toBe(short);
});

test('live coding: typed lines dim, the next one is marked, a click on a code line moves the mark', async ({ page }) => {
  await page.setViewportSize({ width: 600, height: 800 });
  await open(page, 'mode=interactive&scenario=assist', 14);
  await page.evaluate(() => ((Reflect.get(window, '__ovStore') as OverlayStore).layout = { bottom: false, limit: 664, own: null, height: 384, above: 0, inset: 0 }));
  const code = Array.from({ length: 24 }, (_, i) => `const value${i} = ${i};`).join('\n');
  await page.evaluate((text) => {
    const s = (Reflect.get(window, '__ovStore') as OverlayStore);
    s.applyLlm({ type: 'start', req_id: 'lc', qa_id: 'q-lc' as never });
    s.applyLlm({ type: 'meta', req_id: 'lc', template_id: 'livecode', images: 0 } as never);
    s.applyLlm({ type: 'delta', req_id: 'lc', seq: 0, text });
    s.applyLlm({ type: 'done', req_id: 'lc', truncated: false, usage: null });
  }, `Скажите: считаем по шагам.\n\n\`\`\`js\n${code}\n\`\`\``);
  const lines = page.locator('.ans .cl');
  await expect(lines).toHaveCount(24);
  await expect(lines.nth(0)).toHaveClass(/now/);
  await lines.nth(5).click();
  await expect(lines.nth(5)).toHaveClass(/now/);
  await expect(page.locator('.ans .cl.now')).toHaveCount(1);
  await expect(page.locator('.ans .cl.ok')).toHaveCount(5);
  await expect(page.getByTestId('ans-more')).toHaveText('Весь код');
  await expect(page.getByTestId('ans-step')).toHaveText('Шаг 1 из 1');
  await expect(page.getByTestId('ans-srcs')).toHaveCount(0);
  await page.evaluate(() => (Reflect.get(window, '__ovStore') as OverlayStore).setCodeLine(24));
  await expect(page.getByTestId('ans-step')).toHaveText('Готово');
  await page.evaluate(() => (Reflect.get(window, '__ovStore') as OverlayStore).setCodeLine(5));
  await expect(lines.nth(5)).toBeInViewport({ ratio: 1 });
});

test('the old answer has no writing cursor while the next one is awaited, and the resize bar never covers a button', async ({ page }) => {
  await open(page, 'mode=hover&scenario=assist', 14);
  await page.evaluate(() => (Reflect.get(window, '__ovStore') as OverlayStore).applyLlm({ type: 'start', req_id: 'n', qa_id: 'q-n' as never }));
  await expect(page.getByTestId('ans-cancel')).toBeVisible();
  await expect(page.locator('.ans .caret')).toHaveCount(0);
  await page.evaluate(() => (Reflect.get(window, '__ovStore') as OverlayStore).applyLlm({ type: 'error', req_id: 'n', error: { code: 'network', params: {}, detail: null } }));
  const retry = page.locator('.foot [data-testid=ans-retry]');
  const b = (await retry.boundingBox())!;
  const hits = await page.evaluate(({ x, w, y }) => Array.from({ length: Math.floor(w) - 8 }, (_, i) => !!document.elementFromPoint(x + 4 + i, y)?.closest('[data-testid=ans-retry]')).filter((ok) => !ok).length, { x: b.x, w: b.width, y: b.y + b.height - 1.5 });
  expect(hits).toBe(0);
});

test('two problems are shown one under the other, both whole', async ({ page }) => {
  await open(page, 'scenario=assist', 14);
  await page.evaluate(() => {
    const s = (Reflect.get(window, '__ovStore') as OverlayStore);
    s.audioLost = true;
    s.sttError = { recoverable: false };
  });
  await expect(page.getByTestId('audio-lost')).toContainText('Звук звонка пропал');
  await expect(page.getByTestId('stt-failed')).toContainText('Расшифровка остановилась');
  const [a, b] = await rects(page, '[data-testid=audio-lost]', '[data-testid=stt-failed]');
  expect(b!.y).toBeGreaterThanOrEqual(a!.y + a!.height);
  expect(await page.locator('.foot .toast').evaluateAll((els) => els.filter((e) => e.scrollWidth > e.clientWidth + 0.5 || e.scrollHeight > e.clientHeight + 0.5).length)).toBe(0);
  await expect(page.locator('.foot')).toBeInViewport({ ratio: 1 });
});

test('the style menu opens above a still panel when the overlay sits at the bottom', async ({ page }) => {
  await page.setViewportSize({ width: 600, height: 700 });
  await page.goto('/overlay.html?still=1&expose=1&t=60&bare=1&bg=dark&lang=ru&mode=interactive&place=bottom');
  await page.waitForSelector('.ov');
  await page.waitForTimeout(300);
  const panel = () => page.locator('.ov').boundingBox();
  const before = (await panel())!;
  await page.locator('.head .tpl').click();
  const menu = page.getByRole('menu');
  await expect(menu).toHaveClass(/above/);
  await page.waitForTimeout(300);
  expect((await panel())!).toEqual(before);
  const m = (await menu.boundingBox())!;
  expect(m.y).toBeGreaterThanOrEqual(0);
  expect(m.y + m.height).toBeLessThanOrEqual((await page.locator('.head .tpl').boundingBox())!.y);
  await expect(menu.getByRole('menuitemradio')).toHaveCount(8);
});

const TABLE = 'Маржа и привлечение по кварталам: [1]\n\n| | 2 кв. | 3 кв. | Изменение |\n|---|---|---|---|\n| Выручка, млн ₽ | 349 | 412 | +18% |\n| Маржа | 21,3% | 23,4% | +2,1 п.п. |\n| Цена клиента, тыс. ₽ | 86 | 77 | −11% |\n\nВ марже 1,2 п.п. разовые, их лучше назвать отдельно.';
const WIDE = 'Сравнение трёх поставщиков:\n\n| Поставщик | Цена | Срок | Гарантия | Поддержка | Договор |\n|---|---|---|---|---|---|\n| Альфа Логистик | 1,2 млн ₽ | 14 дней | 2 года | круглосуточно | на год |\n| Бета Транс | 980 тыс. ₽ | 21 день | 1 год | по будням | на квартал |\n\nЕсли важен срок, берите Альфу.';
const writeAnswer = (page: Page, text: string) =>
  page.evaluate((text) => {
    const s = Reflect.get(window, '__ovStore') as OverlayStore;
    const req_id = `tb${s.askSeq}`;
    s.applyLlm({ type: 'start', req_id, qa_id: 'q-tb' as never });
    s.applyLlm({ type: 'delta', req_id, seq: 0, text });
    s.applyLlm({ type: 'done', req_id, truncated: false, usage: null });
  }, text);

for (const font of [12, 14, 18]) {
  test(`tables: up to four columns stay a table, more become short paragraphs, nothing is cut (${font}px)`, async ({ page }) => {
    await page.setViewportSize({ width: 560, height: 800 });
    await open(page, 'mode=hover&scenario=assist', font);
    await writeAnswer(page, TABLE);
    await expect(page.locator('.ans table tbody tr')).toHaveCount(3);
    await expect(page.locator('.ans tbody tr').nth(1).locator('td').nth(1)).toHaveCSS('text-align', 'right');
    const cut = () => page.locator('.ans .tbl').evaluateAll((els) => els.filter((e) => e.scrollWidth > e.clientWidth + 1 || e.getBoundingClientRect().right > e.parentElement!.getBoundingClientRect().right + 1).length);
    expect(await cut()).toBe(0);
    await writeAnswer(page, WIDE);
    await expect(page.locator('.ans table')).toHaveCount(0);
    await expect(page.locator('.ans .tbl p').first()).toHaveText('Альфа Логистик цена 1,2 млн ₽, срок 14 дней, гарантия 2 года, поддержка круглосуточно, договор на год');
    expect(await cut()).toBe(0);
  });
}

for (const font of [12, 14, 18]) {
  for (const extra of ['answer', 'table', 'problems', 'typing', 'code'] as const) {
    test(`a 720 point screen: ${extra} at ${font}px keeps the header, the bottom line and three lines of the answer`, async ({ page }) => {
      await page.setViewportSize({ width: 560, height: 700 });
      await open(page, `mode=${extra === 'typing' ? 'interactive' : 'passive'}&scenario=assist`, font);
      await page.evaluate(() => ((Reflect.get(window, '__ovStore') as OverlayStore).layout = { bottom: false, limit: 480, own: null, height: 480, above: 0, inset: 0 }));
      const para = 'Маржа выросла с 21,3% до 23,4%, в основном за счёт партнёрского канала. ';
      await writeAnswer(page, extra === 'table' ? `${TABLE}\n\n${para.repeat(12)}` : extra === 'code' ? `Скажите так.\n\n\`\`\`js\n${'const a = 1;\n'.repeat(40)}\`\`\`` : para.repeat(20));
      if (extra === 'problems')
        await page.evaluate(() => {
          const s = Reflect.get(window, '__ovStore') as OverlayStore;
          s.audioLost = true;
          s.sttError = { recoverable: false };
        });
      await page.waitForTimeout(900);
      if (extra !== 'typing') await page.evaluate(() => ((Reflect.get(window, '__ovStore') as OverlayStore).mode = 'hover'));
      const m = await page.evaluate(() => {
        const r = (q: string) => document.querySelector(q)!.getBoundingClientRect();
        return { panel: r('.ov').height, foot: r('.foot').bottom - r('.ov').top, row: r('.ans .fo').bottom - r('.ov').top, head: r('.head').top - r('.ov').top, body: r('.ans .body').height, line: parseFloat(getComputedStyle(document.querySelector('.ans')!).lineHeight) };
      });
      expect(m.panel).toBeLessThanOrEqual(480);
      expect(m.head).toBeGreaterThanOrEqual(0);
      expect(m.foot).toBeLessThanOrEqual(m.panel + 0.5);
      expect(m.row).toBeLessThan(m.foot);
      expect(m.body).toBeGreaterThanOrEqual(3 * m.line);
      await expect(page.getByTestId('ans-more')).toBeVisible();
    });
  }
}

for (const [bg, menu, said, mark, red] of [
  ['dark', '26, 26, 31', 0.5, 0.3, '255, 107, 109'],
  ['light', '237, 237, 238', 0.54, 0.42, '190, 18, 28'],
  ['color', '53, 28, 90', 0.56, 0.4, '255, 125, 127'],
] as const) {
  test(`sketch values (${bg}): menu, record dot, said text, mark, caret and line heights`, async ({ page }) => {
    await page.goto(`/overlay.html?still=1&expose=1&t=25&bare=1&bg=${bg}&lang=ru&scenario=assist&mode=interactive&menu=1`);
    await page.waitForSelector('.menu');
    await page.evaluate(() => {
      const s = Reflect.get(window, '__ovStore') as OverlayStore;
      s.fontPx = 18;
      s.applyStt({ stream: 'system', utt: 9, rev: 0, kind: 'partial', text: 'Вопрос', lang: null, t_start_ns: 0, t_audio_end_ns: 0, t_emit_ns: 0 });
      s.said = 0;
    });
    const css = (sel: string, prop: string) => page.locator(sel).first().evaluate((e, p) => getComputedStyle(e).getPropertyValue(p), prop);
    const alpha = async (sel: string, prop: string) => Number((await css(sel, prop)).match(/[\d.]+/g)![3]);
    await expect.poll(() => css('.menu', 'background-color')).toBe(`rgb(${menu})`);
    await expect.poll(() => css('.rec i', 'background-color')).toBe(`rgb(${red})`);
    await expect.poll(() => alpha('.ans .s.said', 'color')).toBeCloseTo(said, 2);
    await expect.poll(() => alpha('.ans .s.cur', 'background-color')).toBeCloseTo(mark, 2);
    await expect.poll(() => alpha('.foot .hints', 'color')).toBeCloseTo(0.6, 2);
    expect(await page.locator('.sub .caret').evaluate((e) => {
      const probe = e.parentElement!.appendChild(document.createElement('i'));
      probe.style.color = 'var(--tx)';
      const want = getComputedStyle(probe).color;
      probe.remove();
      return getComputedStyle(e).backgroundColor === want;
    })).toBe(true);
    expect(await css('.head .shots', 'line-height')).toBe('16px');
    expect(await css('.foot .hints kbd', 'line-height')).toBe('20px');
  });
}

test('sketch details: style arrow, hover fill, clear cross, retry key sign and the reading mark', async ({ page }) => {
  await open(page, 'mode=interactive&scenario=assist', 14);
  const text = 'Первое предложение. Второе предложение. Третье.';
  await answer(page, text);
  await page.evaluate(() => {
    const s = Reflect.get(window, '__ovStore') as OverlayStore;
    s.setQueue(1, []);
    s.aiIssue = 'offline';
    s.said = 0;
  });
  const css = (sel: string, prop: string) => page.locator(sel).first().evaluate((e, p) => getComputedStyle(e).getPropertyValue(p), prop);
  expect(await css('.head .tpl .caret-d', 'opacity')).toBe('0.8');
  expect(await css('.head .clr svg', 'stroke-width')).toBe('1.5px');
  expect(await css('.foot .tb kbd', 'border-left-width')).toBe('0px');
  expect(await css('.foot .tb kbd', 'margin-left')).toBe('3px');
  for (const [sel, lights] of [['.head .stop', true], ['.head .tpl', false], ['.foot .tb', false]] as const) {
    await page.mouse.move(0, 0);
    const rest = await css(sel, 'background-color');
    await page.locator(sel).first().hover();
    expect((await css(sel, 'background-color')) !== rest, sel).toBe(lights);
  }
  expect(await page.locator('.ans .s.cur').textContent()).toBe('Второе предложение.');
  expect(await page.locator('.ans .bt .p').textContent()).toBe(text);
});

test('the status text takes its line height from the answer', async ({ page }) => {
  await open(page, 'scenario=assist', 18);
  await answer(page, SHORT, { cancel: true });
  expect(await page.locator('.ans .st').evaluate((e) => getComputedStyle(e).lineHeight)).toBe('25px');
});

for (const gap of ['\n', '\n\n']) {
  test(`live coding: 12px under the spoken intro (${gap.length} line breaks)`, async ({ page }) => {
    await open(page, 'scenario=assist', 14);
    await page.evaluate((text) => {
      const s = Reflect.get(window, '__ovStore') as OverlayStore;
      s.applyLlm({ type: 'start', req_id: 'say', qa_id: 'q-say' as never });
      s.applyLlm({ type: 'meta', req_id: 'say', template_id: 'livecode', images: 0 } as never);
      s.applyLlm({ type: 'delta', req_id: 'say', seq: 0, text });
      s.applyLlm({ type: 'done', req_id: 'say', truncated: false, usage: null });
    }, `Считаю по шагам.${gap}**Импорт**\n\n\`\`\`py\nimport os\n\`\`\``);
    const p = page.locator('.ans .p');
    await expect(p).toHaveCount(2);
    const [say, title] = await p.evaluateAll((els) => els.map((e) => e.getBoundingClientRect().toJSON() as DOMRect));
    expect(title!.top - say!.bottom).toBeCloseTo(12, 0);
  });
}

test('sketch values: font smoothing, count weight, timer width and thumbnail outline', async ({ page }) => {
  await open(page, 'scenario=assist', 14);
  expect(await page.evaluate(() => getComputedStyle(document.body).getPropertyValue('-webkit-font-smoothing'))).not.toBe('antialiased');
  await expect(page.locator('.head .shots .lbl')).toHaveCSS('font-weight', '500');
  const [timer, eight] = await page.locator('.head .rec .lbl').evaluate((e) => {
    const probe = e.parentElement!.appendChild(document.createElement('span'));
    probe.textContent = '00:00:00';
    probe.style.font = '500 12px/16px var(--mono)';
    const out = [e.getBoundingClientRect().width, probe.getBoundingClientRect().width];
    probe.remove();
    return out;
  });
  expect(timer).toBeCloseTo(eight!, 1);
  const thumb = page.locator('.head img.thumb').first();
  await expect(thumb).toHaveCSS('border-top-width', '0px');
  await expect(thumb).toHaveCSS('outline-style', 'solid');
  await expect(thumb).toHaveCSS('outline-width', '1px');
  await expect(thumb).toHaveCSS('outline-offset', '-1px');
  expect(Number((await thumb.evaluate((e) => getComputedStyle(e).outlineColor)).match(/[\d.]+/g)![3])).toBeCloseTo(0.17, 2);
});

test('the style menu rings the selected item for the keyboard only', async ({ page }) => {
  await open(page, 'mode=interactive&scenario=assist', 14);
  const sel = page.locator('.menu button.sel');
  await page.locator('.head .tpl').click();
  await expect(sel).toBeFocused();
  await expect(sel).toHaveCSS('outline-style', 'none');
  await page.keyboard.press('Escape');
  await expect(page.locator('.menu')).toHaveCount(0);
  await page.keyboard.press('Space');
  await expect(sel).toBeFocused();
  await expect(sel).toHaveCSS('outline-style', 'solid');
});

async function longAnswer(page: Page, kind: 'code' | 'reading', own?: string) {
  await page.setViewportSize({ width: 600, height: 800 });
  await open(page, 'mode=interactive&scenario=assist', 14);
  await page.evaluate(() => ((Reflect.get(window, '__ovStore') as OverlayStore).layout = { bottom: false, limit: 664, own: null, height: 384, above: 0, inset: 0 }));
  const text = own ?? (kind === 'code' ? `Считаю по шагам.\n\n**Значения**\n\n\`\`\`js\n${Array.from({ length: 40 }, (_, i) => `const value${i} = ${i};`).join('\n')}\n\`\`\`` : `${LONG}\n\n${LONG}\n\n${LONG}`);
  await page.evaluate(([text, template]) => {
    const s = Reflect.get(window, '__ovStore') as OverlayStore;
    s.applyLlm({ type: 'start', req_id: 'end', qa_id: 'q-end' as never });
    s.applyLlm({ type: 'meta', req_id: 'end', template_id: template, images: 0 } as never);
    s.applyLlm({ type: 'delta', req_id: 'end', seq: 0, text: text! });
    s.applyLlm({ type: 'done', req_id: 'end', truncated: false, usage: null });
  }, [text, kind === 'code' ? 'livecode' : 'brief']);
  await page.waitForTimeout(300);
}
const step = (page: Page, kind: 'code' | 'reading', at: 'middle' | 'end') =>
  page.evaluate(([kind, at]) => {
    const s = Reflect.get(window, '__ovStore') as OverlayStore;
    if (kind === 'code') s.setCodeLine(at === 'end' ? 40 : 20);
    else s.said = at === 'end' ? document.querySelectorAll('.ans .s').length - 1 : 4;
  }, [kind, at] as const);
const scrolled = (page: Page) => page.getByTestId('ans-body').evaluate((e) => ({ top: e.scrollTop, left: e.scrollHeight - e.clientHeight - e.scrollTop }));

for (const kind of ['code', 'reading'] as const) {
  test(`${kind}: a jump from the middle to the end leaves the end in view`, async ({ page }) => {
    await longAnswer(page, kind);
    expect((await scrolled(page)).top).toBe(0);
    await step(page, kind, 'middle');
    await expect.poll(async () => (await scrolled(page)).top).toBeGreaterThan(0);
    await page.waitForTimeout(500);
    expect((await scrolled(page)).left).toBeGreaterThan(40);
    await step(page, kind, 'end');
    await expect.poll(async () => (await scrolled(page)).left).toBeLessThanOrEqual(1);
    await expect(page.locator(kind === 'code' ? '.ans .cl' : '.ans .s').last()).toBeInViewport();
  });
}

const say = (page: Page, last: number) => page.evaluate((last) => ((Reflect.get(window, '__ovStore') as OverlayStore).said = last), last);

test('reading: after the last sentence, the code that follows stands at its first line', async ({ page }) => {
  const code = Array.from({ length: 40 }, (_, i) => `const value${i} = ${i};`).join('\n');
  await longAnswer(page, 'reading', `${LONG}\n\n\`\`\`js\n${code}\n\`\`\``);
  await say(page, (await page.locator('.ans .s').count()) - 1);
  await expect.poll(async () => (await scrolled(page)).top).toBeGreaterThan(0);
  await page.waitForTimeout(500);
  await expect(page.locator('.ans .cl').first()).toBeInViewport();
  expect((await scrolled(page)).left).toBeGreaterThan(40);
});

test('reading: the table after the last said sentence is not scrolled past', async ({ page }) => {
  const table = `| Регион | Выручка |\n| --- | --- |\n${Array.from({ length: 6 }, (_, i) => `| Регион ${i} | ${i} |`).join('\n')}`;
  await longAnswer(page, 'reading', `${LONG}\n\n${table}\n\n${LONG}\n\n${LONG}`);
  await say(page, (await page.locator('.ans .s').count()) / 3 - 1);
  await expect.poll(async () => (await scrolled(page)).top).toBeGreaterThan(0);
  await page.waitForTimeout(500);
  await expect(page.locator('.ans table.tbl tr').first()).toBeInViewport();
});

const resize = async (page: Page, px: number) => {
  await page.evaluate((px) => ((Reflect.get(window, '__ovStore') as OverlayStore).fontPx = px), px);
  await page.waitForTimeout(500);
};
async function pinnedAtEnd(page: Page, kind: 'code' | 'reading') {
  await longAnswer(page, kind);
  await step(page, kind, 'end');
  await expect.poll(async () => (await scrolled(page)).left).toBeLessThanOrEqual(1);
  await page.waitForTimeout(600);
}

for (const kind of ['code', 'reading'] as const) {
  test(`${kind}: at the end, the end stays in view when the text size changes`, async ({ page }) => {
    await pinnedAtEnd(page, kind);
    for (const px of [18, 12]) {
      await resize(page, px);
      expect((await scrolled(page)).left).toBeLessThanOrEqual(1);
    }
  });
}

test('after the end, a new long answer stands at its first line', async ({ page }) => {
  await pinnedAtEnd(page, 'reading');
  const llm = (e: object) => page.evaluate((e) => (Reflect.get(window, '__ovStore') as OverlayStore).applyLlm(e as never), e);
  await llm({ type: 'start', req_id: 'next', qa_id: 'q-next' });
  for (const seq of [0, 1, 2]) {
    await llm({ type: 'delta', req_id: 'next', seq, text: `${LONG}\n\n${LONG}\n\n` });
    await page.waitForTimeout(300);
    expect((await scrolled(page)).top).toBe(0);
  }
  await llm({ type: 'done', req_id: 'next', truncated: false, usage: null });
  await page.waitForTimeout(500);
  expect((await scrolled(page)).top).toBe(0);
  await resize(page, 18);
  expect((await scrolled(page)).top).toBe(0);
  expect((await scrolled(page)).left).toBeGreaterThan(40);
});

test('after the end, a scroll by hand stays when the window changes', async ({ page }) => {
  await pinnedAtEnd(page, 'reading');
  await resize(page, 15);
  expect((await scrolled(page)).left).toBeLessThanOrEqual(1);
  await page.getByTestId('ans-body').hover();
  await page.mouse.wheel(0, -200);
  await expect.poll(async () => (await scrolled(page)).left).toBeGreaterThan(100);
  await resize(page, 16);
  expect((await scrolled(page)).left).toBeGreaterThan(100);
});

for (const key of ['ArrowDown', 'PageUp', 'Tab']) {
  test(`after the end, scrolling with ${key} stays when the window changes`, async ({ page }) => {
    await pinnedAtEnd(page, 'code');
    const first = page.locator('.ans button.cl').first();
    await first.focus();
    await resize(page, 15);
    expect((await scrolled(page)).left).toBeLessThanOrEqual(1);
    await first.blur();
    await first.focus();
    await expect.poll(async () => (await scrolled(page)).left).toBeGreaterThan(100);
    await page.keyboard.press(key);
    await page.waitForTimeout(300);
    await resize(page, 16);
    expect((await scrolled(page)).left).toBeGreaterThan(100);
  });
}

interface Refusal {
  id: string;
  fresh?: boolean;
  silent?: boolean;
  stt?: 'no_credit' | 'api_key_rejected';
  ai?: string | null;
  text: (lang: 'ru' | 'en') => string;
}

const one = (a: string) => (lang: 'ru' | 'en') => ot('overlay.noCredit', lang, { a });
const two = (lang: 'ru' | 'en') => ot('overlay.noCredit.both', lang, { a: 'Soniox', b: 'OpenRouter' });
const REFUSALS: Refusal[] = [
  { id: 'stt', stt: 'no_credit', text: one('Soniox') },
  { id: 'stt-start', fresh: true, silent: true, stt: 'no_credit', text: one('Soniox') },
  { id: 'ai-first', fresh: true, ai: 'OpenRouter', text: one('OpenRouter') },
  { id: 'ai', ai: 'OpenRouter', text: one('OpenRouter') },
  { id: 'both', stt: 'no_credit', ai: 'OpenRouter', text: two },
  { id: 'both-first', fresh: true, stt: 'no_credit', ai: 'OpenRouter', text: two },
  { id: 'nameless', ai: null, text: (lang) => ot('overlay.noCredit.unnamed', lang) },
  { id: 'key', stt: 'api_key_rejected', text: (lang) => ot('overlay.badKey', lang, { a: 'Soniox' }) },
];

for (const bg of ['dark', 'light'] as const) {
  for (const lang of LANGS) {
    for (const r of REFUSALS) {
      test(`no credit: ${r.id} is one line with one button at 560 (${bg}, ${lang})`, async ({ page }, info) => {
        await page.setViewportSize({ width: 560, height: 384 });
        await page.goto(`/overlay.html?scenario=assist&still=1&expose=1&t=60&bare=1&bg=${bg}&lang=${lang}`);
        await page.waitForSelector('.ov');
        await page.evaluate(({ fresh, silent, stt, ai }) => {
          const s = Reflect.get(window, '__ovStore') as OverlayStore;
          if (fresh) s.reset();
          if (fresh && !silent) s.applyStt({ stream: 'system', utt: 1, rev: 0, kind: 'final', text: 'EBITDA margin?', lang: null, t_start_ns: 0, t_audio_end_ns: 0, t_emit_ns: 0 });
          if (stt) s.applySttError({ stream: 'system', recoverable: false, code: stt, service: 'Soniox' });
          if (ai !== undefined) {
            s.applyLlm({ type: 'start', req_id: 'n', qa_id: 'q-n' as never });
            s.applyLlm({ type: 'error', req_id: 'n', error: { code: 'no_credit', params: ai ? { service: ai } : {}, detail: null } as never });
          }
        }, { fresh: r.fresh, silent: r.silent, stt: r.stt, ai: r.ai });
        const line = page.getByText(r.text(lang), { exact: true });
        await expect(line).toHaveCount(1);
        await expect(line).toBeInViewport({ ratio: 1 });
        expect(await line.evaluate((e) => {
          const range = document.createRange();
          range.selectNodeContents(e);
          return { rows: new Set([...range.getClientRects()].map((x) => Math.round(x.y))).size, cut: e.scrollWidth > e.clientWidth + 0.5 && e.clientWidth > 0 };
        })).toEqual({ rows: 1, cut: false });
        await expect(page.getByTestId('open-settings')).toHaveCount(1);
        await expect(page.getByTestId('ans-retry')).toHaveCount(0);
        await expect(page.getByTestId('stt-not-started')).toHaveCount(r.silent ? 1 : 0);
        await page.screenshot({ path: info.outputPath(`no-credit-${info.project.name}-${r.id}-${lang}-${bg}.png`) });
      });
    }
  }
}

for (const bg of ['dark', 'light'] as const) {
  for (const lang of LANGS) {
    for (const [id, fresh, code] of [['key-ai', false, 'no_credit'], ['key-ai-first', true, 'no_credit'], ['keys', false, 'api_key_rejected'], ['keys-first', true, 'api_key_rejected']] as const) {
      test(`two refusals: ${id} has one settings button, with the AI line (${bg}, ${lang})`, async ({ page }, info) => {
        await page.setViewportSize({ width: 560, height: 384 });
        await page.goto(`/overlay.html?scenario=assist&still=1&expose=1&t=60&bare=1&bg=${bg}&lang=${lang}`);
        await page.waitForSelector('.ov');
        await page.evaluate(({ fresh, code }) => {
          const s = Reflect.get(window, '__ovStore') as OverlayStore;
          if (fresh) s.reset();
          s.applySttError({ stream: 'system', recoverable: false, code: 'api_key_rejected', service: 'Soniox' });
          s.applyLlm({ type: 'start', req_id: 'n', qa_id: 'q-n' as never });
          s.applyLlm({ type: 'error', req_id: 'n', error: { code, params: { service: 'OpenRouter' }, detail: null } as never });
        }, { fresh, code });
        const key = page.getByTestId('stt-failed');
        const ai = page.getByTestId(fresh ? 'ans-problem' : 'answer');
        await expect(key).toContainText(ot('overlay.badKey', lang, { a: 'Soniox' }));
        await expect(ai).toContainText(ot(code === 'no_credit' ? 'overlay.noCredit' : 'overlay.badKey', lang, { a: 'OpenRouter' }));
        await expect(page.getByTestId('open-settings')).toHaveCount(1);
        await expect(page.locator(fresh ? '.ans' : '[data-testid=answer]').getByTestId('open-settings')).toHaveCount(1);
        const top = (await key.boundingBox())!.y;
        const other = (await ai.boundingBox())!.y;
        expect(fresh ? top - other : other - top).toBeGreaterThan(0);
        await page.screenshot({ path: info.outputPath(`no-credit-${info.project.name}-${id}-${lang}-${bg}.png`) });
      });
    }
  }
}
