import { expect, test } from '@playwright/test';
import { measureContrast } from './lib/contrast';
import { dupWords } from './lib/lint';

test.use({ viewport: { width: 600, height: 384 }, locale: 'en-US', timezoneId: 'UTC' });

const url = (q: string) => `/overlay.html?still=1&t=60&lang=en&bare=1&${q}`;

test('F5 text blocks pick their colour per region and the scrim is a smooth gradient', async ({ page }) => {
  await page.goto(url('bg=split'));
  await page.waitForSelector('.scrim');
  await page.waitForTimeout(400);
  const fg = await page.evaluate(() => [...document.querySelectorAll<HTMLElement>('.ov [data-blk]')].map((e) => ({ cls: e.className.split(' ')[0], fg: e.style.getPropertyValue('--fg') })));
  expect(fg.length).toBeGreaterThanOrEqual(8);
  for (const b of fg) expect(b.fg, b.cls).toMatch(/^\d+,\d+,\d+$/);
  const bottom = fg.find((b) => b.cls === 'foot')!;
  expect(bottom.fg).toBe('255,255,255');
  const bg = await page.evaluate(() => getComputedStyle(document.querySelector('.scrim i')!).backgroundImage);
  expect(bg).toContain('linear-gradient');
});

test('F5 without a grid the global tone applies (no per-block overrides)', async ({ page }) => {
  await page.goto(url('bg=split&grid=0'));
  await page.waitForSelector('.scrim');
  await page.waitForTimeout(300);
  const overrides = await page.evaluate(() => [...document.querySelectorAll<HTMLElement>('.ov [data-blk]')].filter((e) => e.style.getPropertyValue('--fg')).length);
  expect(overrides).toBe(0);
});

test('F5 text over every region of the split backdrop is legible', async ({ page }) => {
  await page.goto(url('bg=split'));
  await page.waitForSelector('.scrim');
  await page.waitForTimeout(400);
  const c = await measureContrast(page, '.frame', ['.bar']);
  const bad = c.filter((x) => x.ratio < (x.quiet ? 4.35 : 4.5)).map((x) => `${x.sel} "${x.text}" ${x.ratio}:1`);
  expect(bad).toEqual([]);
});

test('F5 source numbers and file names stay legible over a split backdrop', async ({ page }) => {
  await page.goto(url('bg=split&expose=1'));
  await page.waitForSelector('.scrim');
  await page.evaluate(() => {
    const s = Reflect.get(window, '__ovStore');
    const ref = (cite: number, title: string) => ({ kind: 'doc', id: `d${cite}`, folder: { kind: 'unsorted' }, title, at_s: null, page: null, heading_path: [], chunk_id: `c${cite}`, pinned: false, cite });
    s.applyLlm({ type: 'start', req_id: 'sp', qa_id: 'sp' });
    s.applyLlm({ type: 'sources', req_id: 'sp', sources: [ref(1, 'Отчёт за третий квартал по сегментам.pdf'), ref(2, 'Маркетинг и привлечение клиентов.xlsx'), ref(3, 'Созвон.md')], withheld: 0, unsearched: false });
    s.applyLlm({ type: 'delta', req_id: 'sp', seq: 0, text: 'Маржа [1] выросла за счёт партнёрского канала [2], и это видно по каждому сегменту отдельно [3].' });
    s.applyLlm({ type: 'done', req_id: 'sp', truncated: false, usage: null });
  });
  await page.waitForTimeout(900);
  const c = await measureContrast(page, '.frame', ['.bar']);
  await expect(page.locator('.ans .cite')).toHaveCount(3);
  await expect(page.locator('.ans .srcs .chip')).toHaveCount(3);
  expect(c.filter((x) => x.ratio < (x.quiet ? 4.35 : 4.5)).map((x) => `${x.sel} "${x.text}" ${x.ratio}:1`)).toEqual([]);
  expect(await page.locator('.ans .srcs .chip').evaluateAll((els) => els.filter((e) => getComputedStyle(e).backgroundImage !== 'none').length)).toBe(0);
});

test('F5 a button across a dark and a light half keeps its fill, arrow and lines on both', async ({ page }) => {
  await page.goto(url('bg=split&expose=1'));
  await page.addStyleTag({ content: '.frame{margin-left:40px!important;width:600px!important}' });
  await page.setViewportSize({ width: 640, height: 400 });
  await page.waitForTimeout(700);
  await expect(page.locator('.tpl-wrap')).toHaveAttribute('data-mixed', '');
  await expect(page.locator('.tpl svg')).toHaveCSS('color', 'rgb(128, 128, 128)');
  await expect(page.locator('.tpl')).toHaveCSS('background-color', 'rgba(128, 128, 128, 0.24)');
});

test('F6 text size setting changes the answer and subtitle text live', async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto('/overlay.html?still=1&bg=dark&t=60&lang=en');
  await page.waitForSelector('.ans .body');
  const size = (sel: string) => page.locator(sel).first().evaluate((e) => parseFloat(getComputedStyle(e).fontSize));
  const before = { ans: await size('.ans .body'), sub: await size('.sub .txt') };
  await page.locator('.bar select').nth(3).selectOption('15');
  await page.waitForTimeout(100);
  const after = { ans: await size('.ans .body'), sub: await size('.sub .txt') };
  expect(after.ans).toBeGreaterThan(before.ans);
  expect(after.sub).toBeGreaterThan(before.sub);
});

test('F8 header has a labelled Stop button that stops with one click', async ({ page }) => {
  await page.goto(url('bg=dark&mode=interactive'));
  const stop = page.getByRole('button', { name: 'Stop' });
  await expect(stop).toBeVisible();
  await stop.click();
  await expect(stop).toHaveCount(0);
  await expect(page.locator('.rec.off')).toBeVisible();
});

test('G2 copies plain answer text and confirms the copy briefly', async ({ page }) => {
  await page.addInitScript(() => {
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: (text: string) => { (window as any).__copied = text; return Promise.resolve(); } } });
  });
  await page.goto(url('bg=dark&mode=interactive'));
  const copy = page.getByTestId('ans-copy');
  await expect(copy).toBeVisible();
  await expect(copy).toHaveAttribute('aria-label', 'Copy');
  await copy.click();
  await expect(copy).toHaveAttribute('aria-label', 'Copied');
  expect(await page.evaluate(() => (window as any).__copied)).not.toContain('**');
  await expect(copy).toHaveAttribute('aria-label', 'Copy', { timeout: 2500 });
});

test('G3 Mic and Stop are small icon buttons, labelled by title/aria, light and above the scrim', async ({ page }) => {
  await page.goto('/overlay.html?still=1&t=60&lang=ru&bare=1&mode=interactive');
  const stop = page.getByRole('button', { name: 'Завершить' });
  const mic = page.getByTestId('ov-mic');
  await expect(stop).toBeVisible();
  await expect(mic).toBeVisible();
  await expect(stop).toHaveAttribute('title', 'Завершить');
  expect(await mic.getAttribute('aria-label')).toMatch(/икрофон/);
  await expect(stop.locator('svg')).toHaveCount(1);
  await expect(mic.locator('svg')).toHaveCount(1);
  await expect(stop).toHaveText('');
  await expect(mic).toHaveText('');
  const chipColour = await page.locator('.tpl:not([data-testid=scenario-chip])').evaluate((e) => getComputedStyle(e).color);
  for (const loc of [stop, mic]) {
    const d = await loc.evaluate((e) => { const b = e.getBoundingClientRect(); return { w: b.width, h: b.height, pos: getComputedStyle(e).position, c: getComputedStyle(e).color }; });
    expect(d.w).toBeLessThanOrEqual(28);
    expect(d.h).toBeLessThanOrEqual(28);
    expect(d.pos).toBe('relative');
    expect(d.c).toBe(chipColour);
  }
});

test('G4 streaming answer can be cancelled and remains visibly marked', async ({ page }) => {
  await page.goto('/overlay.html?still=1&bg=dark&t=60&lang=en&bare=1&mode=interactive');
  await page.waitForSelector('.head .tpl');
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
  await page.keyboard.press('Enter');
  const cancel = page.getByTestId('ans-cancel');
  await expect(cancel).toBeVisible();
  await cancel.click();
  await expect(page.getByRole('status')).toHaveText('Answer cancelled');
  await expect(page.getByTestId('ans-copy')).toBeVisible();
});

test('F10 each streamed delta is applied exactly once even when every event arrives twice', async ({ page }) => {
  await page.goto('/overlay.html?bg=dark&t=60&lang=en&bare=1&dup=1');
  await page.waitForSelector('.ans .body');
  await page.getByText('Press').first().waitFor({ state: 'detached', timeout: 20000 }).catch(() => {});
  await page.keyboard.press('Enter');
  const seen: string[] = [];
  for (let i = 0; i < 80; i++) {
    await page.waitForTimeout(100);
    const t = await page.locator('.ans .body').first().innerText().catch(() => '');
    if (t) seen.push(t);
  }
  expect(seen.flatMap((t) => dupWords(t))).toEqual([]);
  const last = seen.at(-1) ?? '';
  expect(last.length).toBeGreaterThan(20);
});

test('F11 text keeps AA contrast over a black/white checkerboard up to transparency 60, and 3:1 at the chosen extreme 90', async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  const bad: string[] = [];
  for (const bg of ['dark', 'light'] as const) {
    for (const t of [0, 60, 90]) {
      await page.goto(`/overlay.html?still=1&bg=${bg}&t=${t}&lang=en`);
      await page.waitForSelector('.frame');
      await page.addStyleTag({ content: '.stage{background:repeating-conic-gradient(#fff 0 25%,#000 0 50%) 0 0/16px 16px !important}.code,.doc,.slide{display:none !important}' });
      await page.waitForTimeout(250);
      const c = await measureContrast(page, '.frame', ['.bar', '.head', '.fo', '.foot', '.spk']);
      for (const x of c.filter((x) => x.ratio < (t === 90 ? 3 : 4.5))) bad.push(`${bg} t${t} ${x.sel} "${x.text}" ${x.ratio}:1`);
    }
  }
  expect(bad).toEqual([]);
});

for (const lang of ['ru', 'en'] as const) {
  for (const px of [13, 15]) {
    test(`header: nothing is truncated or clipped (${lang}, ${px}px, all states)`, async ({ page }) => {
      await page.goto(`/overlay.html?still=1&t=60&lang=${lang}&bare=1&bg=dark&expose=1`);
      await page.waitForSelector('.head .tpl');
      await page.evaluate((n) => {
        (window as unknown as { __ovStore: { fontPx: number } }).__ovStore.fontPx = n;
      }, px);
      const states: Array<[string, string]> = [
        ['passive', `s.setMode('passive'); s.menuOpen = false; s.phase = 'recording'; s.setQueue(2, s.thumbs)`],
        ['interactive', `s.setMode('interactive'); s.menuOpen = false`],
        ['menu open', `s.setMode('interactive'); s.menuOpen = true`],
        ['moving', `s.menuOpen = false; s.setMode('moving')`],
        ['hover', `s.setMode('hover')`],
        ['no queue', `s.setMode('passive'); s.setQueue(0)`],
        ['queue 12', `s.setQueue(12, [])`],
        ['paused', `s.setQueue(2, []); s.phase = 'paused'`],
        ['mic muted', `s.phase = 'recording'; s.micOn = false`],
        ['everything at once', `s.micOn = true; s.micAuto = true; s.captureVisible = true; s.sttBehind = 12; s.setQueue(2, s.thumbs.length ? s.thumbs : [])`],
      ];
      for (const [name, js] of states) {
        await page.evaluate((code) => {
          const s = (window as unknown as { __ovStore: unknown }).__ovStore;
          new Function('s', code)(s);
        }, js);
        await page.waitForTimeout(150);
        const bad = await page.evaluate(() => {
          const out: string[] = [];
          const head = document.querySelector<HTMLElement>('.head')!;
          const hr = head.getBoundingClientRect();
          const ov = document.querySelector<HTMLElement>('.ov')!.getBoundingClientRect();
          if (head.scrollWidth > head.clientWidth) out.push(`.head scrollWidth ${head.scrollWidth} > ${head.clientWidth}`);
          const all = [...head.querySelectorAll<HTMLElement>('*')].filter((e) => !e.closest('.sr') && !e.classList.contains('sr') && !(e instanceof SVGElement));
          for (const e of all) {
            const r = e.getBoundingClientRect();
            if (!r.width && !r.height) continue;
            const id = `${e.tagName.toLowerCase()}.${e.className && typeof e.className === 'string' ? e.className : ''}«${(e.textContent ?? '').trim().slice(0, 20)}»`;
            if (!e.querySelector('.menu') && e.scrollWidth > e.clientWidth + 0.5) out.push(`${id} scrollWidth ${e.scrollWidth} > clientWidth ${e.clientWidth}`);
            if (e.closest('.menu')) {
              if (r.right > ov.right + 0.5 || r.left < ov.left - 0.5) out.push(`${id} outside overlay`);
            } else if (r.right > hr.right - 0.5 + 16 || r.left < hr.left - 0.5) out.push(`${id} outside header`);
            if (getComputedStyle(e).textOverflow === 'ellipsis' && e.scrollWidth > e.clientWidth) out.push(`${id} ellipsised`);
          }
          return out;
        });
        expect(bad, `${lang} ${px}px ${name}`).toEqual([]);
      }
    });
  }
}

test('G10 complement refusal explains that there is nothing to add', async ({ page }) => {
  await page.goto('/overlay.html?still=1&t=60&lang=ru&bare=1&expose=1');
  await page.waitForSelector('.ov');
  await page.evaluate(() => {
    const s = Reflect.get(window, '__ovStore');
    s.reset();
    s.applyLlm({ type: 'start', req_id: 'empty', qa_id: 'empty-qa' });
    s.applyLlm({ type: 'error', req_id: 'empty', error: { code: 'my_answer_empty', params: {}, detail: null } });
  });
  await expect(page.getByTestId('ans-problem')).toHaveText('Сначала скажите ответ — дополнять пока нечего');
  await expect(page.getByTestId('ans-retry')).toHaveCount(0);
});

test('G12 slow answer shows live elapsed time and can be cancelled', async ({ page }) => {
  await page.clock.install();
  await page.goto('/overlay.html?still=1&t=60&lang=ru&bare=1&slow=1&expose=1&mode=interactive');
  await page.waitForSelector('.ov');
  await page.evaluate(() => Reflect.get(window, '__ovStore').reset());
  await page.evaluate(() => Reflect.get(window, '__ovStore').applyLlm({ type: 'start', req_id: 'slow', qa_id: 'slow-qa' }));
  await expect(page.getByTestId('ans-cancel')).toHaveText('Отменить');
  await page.clock.runFor(6_000);
  await expect(page.locator('.ans .body')).toContainText('ИИ отвечает дольше обычного, 6 с');
  await page.clock.runFor(14_000);
  await expect(page.locator('.ans .body')).toContainText('ИИ отвечает дольше обычного, 20 с');
});
