import { expect, test, type Page } from '@playwright/test';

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

test('O6 past the 60 line cap both streams grow and the end stays in view; a wheel scroll up still pauses following', async ({ page }) => {
  await page.setViewportSize({ width: 560, height: 384 });
  await page.goto(url('&scenario=assist'));
  await page.waitForSelector('.ov');
  const behind = await page.evaluate(async () => {
    const s = (window as unknown as { __ovStore: { micOn: boolean; applyStt(e: unknown): void } }).__ovStore;
    const frame = () => new Promise((r) => requestAnimationFrame(r));
    const text = (n: number) => 'план на квартал и отчёт по бюджету '.repeat(8).slice(0, n);
    const put = (me: number, utt: number, rev: number, fin: number, len: number) =>
      s.applyStt({ stream: me ? 'me' : 'system', utt, rev, kind: fin ? 'final' : 'partial', text: text(len), lang: null, t_start_ns: 0, t_audio_end_ns: 0, t_emit_ns: 0 });
    s.micOn = true;
    for (let i = 1; i <= 60; i++) put(i % 4 === 0 ? 1 : 0, i, 1, 1, i % 3 ? 113 : 40);
    const steps = [
      [1, 0, 0, 0, 4], [1, 0, 1, 0, 11], [0, 1, 0, 0, 40], [1, 0, 2, 0, 22], [0, 1, 1, 1, 113],
      [0, 2, 0, 0, 7], [1, 0, 3, 0, 35], [0, 2, 1, 0, 11], [1, 0, 4, 0, 52], [1, 0, 5, 0, 62],
      [0, 2, 2, 0, 18], [1, 0, 6, 0, 90], [0, 2, 3, 0, 45], [1, 0, 7, 0, 130], [0, 2, 4, 0, 80],
      [1, 0, 8, 1, 150], [0, 2, 5, 1, 90],
    ];
    const hist = document.querySelector<HTMLElement>('.sub .hist')!;
    const out: number[] = [];
    for (let round = 0; round < 6; round++) {
      for (const [k, step] of steps.entries()) {
        const [me, utt, rev, fin, len] = step as [number, number, number, number, number];
        put(me, 100 + round * 3 + utt, rev, fin, len);
        await frame();
        await frame();
        await new Promise((r) => setTimeout(r, 20));
        const d = hist.scrollHeight - hist.clientHeight - hist.scrollTop;
        if (d > 4) out.push(round * 100 + k);
      }
    }
    return out;
  });
  expect(behind).toEqual([]);

  await page.evaluate(() => (window as unknown as { __ovStore: { setMode(m: string): void } }).__ovStore.setMode('hover'));
  const hist = page.locator('.sub .hist');
  await wheel(page, '.sub .hist', -400);
  const top = await hist.evaluate((e) => e.scrollTop);
  await replay(page, 200, 203);
  expect(await hist.evaluate((e) => e.scrollTop)).toBeLessThanOrEqual(top + 2);
  expect(await hist.evaluate((e) => e.scrollHeight - e.clientHeight - e.scrollTop)).toBeGreaterThan(100);
});
