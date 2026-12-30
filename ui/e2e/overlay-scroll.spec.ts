import { expect, test, type Page } from '@playwright/test';
import type { OverlayStore } from '../src/overlay/store.svelte';

test.use({ viewport: { width: 600, height: 384 }, locale: 'en-US', timezoneId: 'UTC' });

const url = (q = '') => `/overlay.html?still=1&expose=1&t=60&lang=ru&bare=1&bg=dark${q}`;

async function wheel(page: Page, sel: string, dy: number) {
  const box = (await page.locator(sel).boundingBox())!;
  const pos = () => page.locator(sel).evaluate((e) => e.scrollTop);
  const before = await pos();
  for (let k = 0; k < 4; k++) {
    await page.mouse.move(box.x + 40 + k, box.y + 10);
    await page.waitForTimeout(100);
    await page.mouse.wheel(0, dy);
    await page.waitForTimeout(300);
    if ((await pos()) !== before) return;
  }
}

async function replay(page: Page, from: number, to: number): Promise<string> {
  return page.evaluate(
    async ([a, b]) => {
      const s = (window as unknown as { __ovStore: { applyStt(e: unknown): void } }).__ovStore;
      const tick = () => new Promise((r) => setTimeout(r, 0));
      const words = 'мы обсуждаем квартальный отчёт и план на следующий месяц по бюджету'.split(' ');
      let last = '';
      for (let i = a!; i < b!; i++) {
        const utt = i < 80 ? i + 1 : i - 79;
        const stream = i % 5 === 4 ? 'me' : 'system';
        const long = i % 7 === 3;
        const n = long ? 40 : 8 + (i % 6);
        const text = `Реплика ${i + 1} ` + Array.from({ length: n }, (_, k) => words[(i + k) % words.length]).join(' ');
        for (const cut of [Math.ceil(text.length / 3), Math.ceil((text.length * 2) / 3)]) {
          s.applyStt({ stream, utt, rev: 0, kind: 'partial', text: text.slice(0, cut), lang: null, t_start_ns: 0, t_audio_end_ns: 0, t_emit_ns: 0 });
          await tick();
        }
        s.applyStt({ stream, utt, rev: 1, kind: 'final', text, lang: null, t_start_ns: 0, t_audio_end_ns: 0, t_emit_ns: 0 });
        await tick();
        last = text;
      }
      return last;
    },
    [from, to],
  );
}

async function lastVisible(page: Page, text: string) {
  const r = await page.evaluate(() => {
    const hist = document.querySelector('.sub .hist')!.getBoundingClientRect();
    const sub = document.querySelector('.sub')!.getBoundingClientRect();
    const lines = [...document.querySelectorAll<HTMLElement>('.sub .ln')];
    const ln = lines[lines.length - 1]!;
    const b = ln.getBoundingClientRect();
    return { text: ln.innerText, lnBottom: b.bottom, histTop: hist.top, histBottom: hist.bottom, subH: sub.height, n: lines.length };
  });
  expect(r.text).toContain(text.slice(-30));
  expect(r.lnBottom).toBeLessThanOrEqual(r.histBottom + 1.5);
  expect(r.lnBottom).toBeGreaterThan(r.histTop + 4);
  expect(r.subH).toBe(56);
  expect(r.n).toBeLessThanOrEqual(60);
}

test('O6 a long call: the newest line is visible after 3 and after 10 minutes (passive overlay)', async ({ page }) => {
  await page.goto(url());
  await page.waitForSelector('.sub .hist');
  const at3 = await replay(page, 0, 45);
  await lastVisible(page, at3);
  const at10 = await replay(page, 45, 150);
  await lastVisible(page, at10);
  expect(at10).toContain('Реплика 150');
});

test('O6 «Вы» lines follow too, and an engine restart (ids start over) does not freeze the subtitles', async ({ page }) => {
  await page.goto(url());
  await page.waitForSelector('.sub .hist');
  await replay(page, 70, 95);
  const last = await replay(page, 95, 100);
  await lastVisible(page, last);
  await expect(page.locator('.sub .ln').last().locator('.spk')).toHaveText('Вы');
});

test('O6 history scrolls while clickable and stays put; auto-follow resumes after idle', async ({ page }) => {
  await page.goto(url('&mode=hover'));
  await page.waitForSelector('.sub .hist');
  await replay(page, 0, 30);
  const hist = page.locator('.sub .hist');
  const box = (await hist.boundingBox())!;
  await page.mouse.move(box.x + 40, box.y + 10);
  await wheel(page, '.sub .hist', -400);
  const top = await hist.evaluate((e) => e.scrollTop);
  expect(top).toBeLessThan(await hist.evaluate((e) => e.scrollHeight - e.clientHeight - 4));
  const last = await replay(page, 30, 34);
  expect(await hist.evaluate((e) => e.scrollTop)).toBeLessThanOrEqual(top + 2);
  await page.waitForTimeout(4600);
  await lastVisible(page, last);
});

test('O6 passive overlay does not scroll by wheel (click-through, overflow hidden)', async ({ page }) => {
  await page.goto(url());
  await page.waitForSelector('.sub .hist');
  await replay(page, 0, 30);
  expect(await page.locator('.sub .hist').evaluate((e) => getComputedStyle(e).overflowY)).toBe('hidden');
});

const LONG = Array.from({ length: 36 }, (_, i) => `${i + 1}. **Пункт ${i + 1}**: довольно длинное объяснение, которое занимает несколько строк в окне ответа.`).join('\n');

async function stream(page: Page, from: number, to: number) {
  await page.evaluate(
    async ([a, b, full]) => {
      const s = (window as unknown as { __ovStore: { applyLlm(e: unknown): void } }).__ovStore;
      const lines = (full as string).split('\n');
      if (a === 0) s.applyLlm({ type: 'start', req_id: 'long', qa_id: 'q' });
      for (let i = a as number; i < (b as number); i++) {
        s.applyLlm({ type: 'delta', req_id: 'long', seq: i, text: lines[i] + (i < lines.length - 1 ? '\n' : '') });
        await new Promise((r) => setTimeout(r, 0));
      }
      if (b === lines.length) s.applyLlm({ type: 'done', req_id: 'long', truncated: false, usage: null });
    },
    [from, to, LONG] as const,
  );
}

const ansState = (page: Page) =>
  page.evaluate(() => {
    const b = document.querySelector<HTMLElement>('.ans .body')!;
    const ans = document.querySelector('.ans')!.getBoundingClientRect();
    const ov = document.querySelector('.ov')!.getBoundingClientRect();
    const text = b.querySelector('.bt')!.getBoundingClientRect();
    const textEnd = text.bottom - b.getBoundingClientRect().top + b.scrollTop;
    return { top: b.scrollTop, max: textEnd - b.clientHeight, ch: b.clientHeight, ansH: ans.height, ansBottom: ans.bottom, ovBottom: ov.bottom, text: b.innerText };
  });

test('O7 a long streamed answer stays at its first line and inside strict bounds', async ({ page }) => {
  await page.goto(url());
  await page.waitForSelector('.ans .body');
  const h0 = (await ansState(page)).ansH;
  await stream(page, 0, 35);
  const s = await ansState(page);
  expect(s.max).toBeGreaterThan(200);
  expect(s.top).toBe(0);
  await stream(page, 35, 36);
  expect((await ansState(page)).top).toBe(0);
  expect(s.text).toContain('Пункт 35');
  expect((await ansState(page)).text).toContain('Пункт 36');
  const grown = (await ansState(page)).ansH;
  expect(grown).toBe(s.ansH);
  expect(grown).toBeGreaterThan(h0);
  expect((await page.locator('.ov').boundingBox())!.height).toBe(664);
  expect(s.ansBottom).toBeLessThanOrEqual(s.ovBottom + 1);
  await expect(page.locator('.ans .more')).toBeVisible();
});

test('O7 scrolled by hand (hold ⌃): stays put while streaming, «Ещё ↓» moves one step and leaves at the end', async ({ page }) => {
  await page.setViewportSize({ width: 600, height: 700 });
  await page.goto(url('&mode=hover'));
  await page.waitForSelector('.ans .body');
  await stream(page, 0, 20);
  const body = page.locator('.ans .body');
  const box = (await body.boundingBox())!;
  await page.mouse.move(box.x + 60, box.y + 30);
  await wheel(page, '.ans .body', 300);
  const more = page.locator('.ans .more');
  await expect(more).toHaveText('Ещё ↓');
  const top = (await ansState(page)).top;
  expect(top).toBeGreaterThan(0);
  await stream(page, 20, 36);
  const mid = await ansState(page);
  expect(Math.abs(mid.top - top)).toBeLessThanOrEqual(2);
  expect(mid.max).toBeGreaterThan(top + 200);
  await more.click();
  await expect.poll(async () => (await ansState(page)).top).toBeGreaterThan(top + 100);
  expect((await ansState(page)).top).toBeLessThanOrEqual(top + 122);
  await wheel(page, '.ans .body', 5000);
  await expect(more).toHaveCount(0);
  await wheel(page, '.ans .body', -300);
  await expect(more).toBeVisible();
});

async function ctrlWheel(page: Page, sel: string, dy: number, mode = 0) {
  return page.locator(sel).evaluate(
    (el, [d, m]) => {
      const r = el.getBoundingClientRect();
      const ev = new WheelEvent('wheel', { deltaY: d, deltaMode: m, ctrlKey: true, bubbles: true, cancelable: true, clientX: r.x + 40, clientY: r.y + 10 });
      el.dispatchEvent(ev);
      return { prevented: ev.defaultPrevented, scrollTop: el.scrollTop, zoom: window.visualViewport?.scale ?? 1, dpr: window.devicePixelRatio };
    },
    [dy, mode] as const,
  );
}

test('scroll: Ctrl+wheel over the AI answer in passive+hold scrolls it and is not a zoom', async ({ page }) => {
  await page.goto(url('&mode=hover'));
  await page.waitForSelector('.ans .body');
  await stream(page, 0, 36);
  await ctrlWheel(page, '.ans .body', 400);
  const before = (await ansState(page)).top;
  expect(before).toBeGreaterThan(0);
  const r = await ctrlWheel(page, '.ans .body', -150);
  expect(r.prevented).toBe(true);
  expect(r.scrollTop).toBeLessThan(before);
  expect(r.zoom).toBe(1);
  const r2 = await ctrlWheel(page, '.ans .body', 3, 1);
  expect(r2.scrollTop).toBeGreaterThan(r.scrollTop);
});

test('scroll: Ctrl+wheel over the subtitles scrolls the history and is not a zoom', async ({ page }) => {
  await page.goto(url('&mode=hover'));
  await page.waitForSelector('.sub .hist');
  await replay(page, 0, 30);
  const before = await page.locator('.sub .hist').evaluate((e) => e.scrollTop);
  const r = await ctrlWheel(page, '.sub .hist', -120);
  expect(r.prevented).toBe(true);
  expect(r.scrollTop).toBeLessThan(before);
  expect(r.zoom).toBe(1);
});

const OLD = [[0,6,1,45],[1,5,1,62],[0,7,1,40],[0,8,1,73],[1,6,1,60],[0,9,1,94],[1,7,1,53],[0,10,1,148],[0,11,1,84],[0,12,1,65],[0,13,1,91],[1,8,1,66],[1,9,1,17],[1,10,1,19],[0,14,1,11],[1,11,1,35],[0,15,1,52],[1,12,1,42],[0,16,1,58],[1,13,1,38],[1,14,1,29],[0,17,1,24],[0,18,1,70],[0,19,1,46],[0,20,1,72],[0,21,1,168],[1,15,1,41],[1,16,1,17],[1,17,1,36],[0,22,1,86],[1,18,1,42],[1,19,1,27],[0,23,1,114],[1,20,1,38],[0,24,1,45],[0,25,1,36],[0,27,1,103],[1,21,1,75],[0,28,1,60],[0,29,1,40],[1,22,1,40],[1,23,1,35],[0,30,1,64],[1,24,1,39],[1,25,1,105],[0,31,1,18],[0,32,1,16],[0,33,1,126],[1,26,1,52],[1,27,1,52],[0,34,1,62],[0,35,1,76],[0,36,1,60],[0,38,1,90],[0,39,1,79],[0,40,1,67],[1,28,1,59],[1,30,1,22],[0,41,0,86],[1,31,1,21]];
const STEPS = [[0,0,41,13,0,91],[370,0,41,14,0,99],[687,0,41,15,0,101],[1282,0,41,16,0,109],[1659,0,41,17,1,110],[2620,1,33,0,0,4],[2937,1,33,1,0,5],[3121,0,41,18,1,113],[3210,1,33,2,0,11],[3211,0,42,0,0,7],[3534,1,33,3,0,17],[3534,0,42,1,0,11],[3848,1,33,4,0,22],[4171,1,33,5,0,25],[4497,1,33,6,0,32],[4821,1,33,7,0,35],[5140,1,33,8,0,41],[5514,1,33,9,0,52],[5777,1,33,10,0,57],[5778,0,42,2,0,18],[6118,1,33,11,1,62],[6534,0,42,3,0,24]];

async function behind(page: Page) {
  await page.setViewportSize({ width: 560, height: 384 });
  await page.emulateMedia({ reducedMotion: 'no-preference' });
  await page.goto(url('&scenario=assist'));
  await page.waitForSelector('.ov');
  return page.evaluate(
    async ([old, steps]) => {
      const s = Reflect.get(window, '__ovStore') as OverlayStore;
      const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));
      const text = 'план на квартал и отчёт по бюджету '.repeat(12);
      const put = (me: number, utt: number, rev: number, fin: number, len: number) =>
        s.applyStt({ stream: me ? 'me' : 'system', utt, rev, kind: fin ? 'final' : 'partial', text: text.slice(0, len), lang: null, t_start_ns: 0, t_audio_end_ns: 0, t_emit_ns: 0 });
      s.reset();
      s.lines = [];
      s.micOn = true;
      for (const [me, utt, fin, len] of old!) put(me!, utt!, 0, fin!, len!);
      const start = performance.now();
      const bad: number[] = [];
      for (const [at, me, utt, rev, fin, len] of steps!) {
        await wait(Math.max(0, at! - (performance.now() - start)));
        put(me!, utt!, rev!, fin!, len!);
        await wait(40);
        const h = document.querySelector('.sub .hist')!;
        if (h.scrollHeight - h.clientHeight - h.scrollTop > 4) bad.push(at!);
      }
      return bad;
    },
    [OLD, STEPS],
  );
}

test('O6 past the 60 line cap both streams grow and the end stays in view', async ({ page, context }) => {
  const pages = [page, await context.newPage(), await context.newPage(), await context.newPage()];
  expect(await Promise.all(pages.map(behind))).toEqual([[], [], [], []]);
});

test('O6 past the 60 line cap a history scrolled by hand stays on its line and following still resumes', async ({ page }) => {
  await page.goto(url('&mode=hover'));
  await page.waitForSelector('.sub .hist');
  await replay(page, 0, 70);
  const hist = page.locator('.sub .hist');
  const fromEnd = () => hist.evaluate((e) => e.scrollHeight - e.clientHeight - e.scrollTop);
  await wheel(page, '.sub .hist', -300);
  const line = await hist.evaluateHandle((e) => [...e.children].find((c) => c.getBoundingClientRect().bottom > e.getBoundingClientRect().top)!);
  const y = () => line.evaluate((e) => (e.isConnected ? e.getBoundingClientRect().top : NaN));
  const before = await y();
  await replay(page, 70, 73);
  expect(Math.abs((await y()) - before)).toBeLessThanOrEqual(2);
  for (let i = 73; i < 83; i++) {
    await replay(page, i, i + 1);
    await page.waitForTimeout(500);
    if (i === 76) expect(await fromEnd()).toBeGreaterThan(4);
  }
  expect(await fromEnd()).toBeLessThanOrEqual(4);
});

test('O6 a history scrolled one step down and back to where Lowk had put it counts as scrolled by hand', async ({ page }) => {
  await page.goto(url('&mode=hover'));
  await page.waitForSelector('.sub .hist');
  await replay(page, 0, 70);
  const hist = page.locator('.sub .hist');
  const top = () => hist.evaluate((e) => e.scrollTop);
  const fromEnd = () => hist.evaluate((e) => e.scrollHeight - e.clientHeight - e.scrollTop);
  await wheel(page, '.sub .hist', -300);
  const scrolled = await top();
  await replay(page, 70, 71);
  await page.waitForTimeout(300);
  const put = await top();
  expect(put).not.toBe(scrolled);

  await wheel(page, '.sub .hist', 40);
  expect(await top()).toBeGreaterThan(put);
  expect(await fromEnd()).toBeGreaterThan(4);
  await page.waitForTimeout(2500);
  await wheel(page, '.sub .hist', -40);
  expect(await top()).toBe(put);

  const line = await hist.evaluateHandle((e) => [...e.children].find((c) => c.getBoundingClientRect().bottom > e.getBoundingClientRect().top)!);
  const y = () => line.evaluate((e) => (e.isConnected ? e.getBoundingClientRect().top : NaN));
  const before = await y();
  await replay(page, 71, 72);
  expect.soft(Math.abs((await y()) - before)).toBeLessThanOrEqual(2);
  await page.waitForTimeout(1800);
  expect(await fromEnd()).toBeGreaterThan(4);
  expect(Math.abs((await y()) - before)).toBeLessThanOrEqual(2);
  await expect.poll(fromEnd, { timeout: 5000 }).toBeLessThanOrEqual(4);
});
