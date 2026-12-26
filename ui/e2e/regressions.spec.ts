import { expect, test } from '@playwright/test';
import { measureContrast } from './lib/contrast';
import { lintInPage, dupWords, type Issue } from './lib/lint';
import { rects } from './lib/rects';

test.use({ viewport: { width: 1280, height: 800 }, locale: 'en-US', timezoneId: 'UTC' });

test('F1 onboarding fills the window edge-to-edge (no card in a window)', async ({ page }) => {
  await page.goto('/main.html?lang=en#/onboarding/0');
  await page.waitForSelector('.win');
  const r = await page.locator('.win').boundingBox();
  expect(r).toEqual({ x: 0, y: 0, width: 1280, height: 800 });
});

test('F2 header primary button: dot / label / kbd are spaced', async ({ page }) => {
  await page.goto('/main.html?lang=ru#/settings/general');
  await page.waitForSelector('.side .nc button.btn');
  const issues = (await page.evaluate(lintInPage, { root: '.side .nc' })) as Issue[];
  expect(issues.filter((i) => i.rule === 'flex-gap')).toEqual([]);
});

test('F2c sidebar New call button keeps its label and key hint inside it, however long the keys are', async ({ page }) => {
  await page.goto('/main.html?lang=ru&os=windows#/');
  const button = page.locator('.side .nc button.btn.primary');
  const key = button.locator('kbd');
  await expect(key).toHaveText('Ctrl+Shift+R');
  await expect(button).toHaveAttribute('title', 'Ctrl+Shift+R');
  expect(await key.evaluate((e) => e.scrollWidth - e.clientWidth), 'the default hint is whole').toBeLessThanOrEqual(0);
  for (const text of ['Ctrl+Shift+R', 'Ctrl+Alt+Shift+PageDown']) {
    await key.evaluate((e, t) => (e.textContent = t), text);
    const issues = (await page.evaluate(lintInPage, { root: '.side .nc' })) as Issue[];
    expect(issues.filter((i) => i.rule === 'overflow'), text).toEqual([]);
    const [outer, inner] = [(await button.boundingBox())!, (await key.boundingBox())!];
    expect(inner.x + inner.width, text).toBeLessThanOrEqual(outer.x + outer.width);
  }
});

test('F2b gaps between inline chips hold across the whole home screen', async ({ page }) => {
  await page.goto('/main.html?lang=en#/');
  await page.locator('.side .nc button.btn.primary').click();
  await page.waitForSelector('.np');
  const issues = (await page.evaluate(lintInPage, { root: '.np' })) as Issue[];
  expect(issues.filter((i) => i.rule === 'flex-gap')).toEqual([]);
});

test('F11 overlay text keeps a legibility scrim over a worst-case busy background at any opacity', async ({ page }) => {
  const bad: string[] = [];
  for (const t of [0, 60, 90]) {
    await page.goto(`/overlay.html?still=1&bg=dark&t=${t}&lang=en`);
    await page.waitForSelector('.frame');
    await page.addStyleTag({ content: '.stage{background:repeating-conic-gradient(#fff 0 25%,#000 0 50%) 0 0/16px 16px !important}.code,.doc,.slide{display:none !important}' });
    await page.waitForTimeout(200);
    const c = await measureContrast(page, '.frame', ['.bar', '.head', '.fo', '.foot', '.spk']);
    for (const x of c.filter((x) => x.ratio < (t === 90 ? 3 : 4.5))) bad.push(`t${t} ${x.sel} "${x.text}" ${x.ratio}:1`);
  }
  expect(bad).toEqual([]);
});

test('F13 notice and move line stay inside the real 384px overlay window', async ({ page }) => {
  await page.setViewportSize({ width: 600, height: 384 });
  await page.goto('/overlay.html?still=1&bg=dark&t=60&lang=en&bare=1&expose=1');
  await page.waitForSelector('.frame');
  for (const [js, text] of [["s.say('The overlay shows in screen sharing and recordings', true)", 'screen sharing'], ["s.note = null; s.setMode('moving')", 'Drag the overlay']] as const) {
    await page.evaluate((code) => new Function('s', code)(Reflect.get(window, '__ovStore')), js);
    const line = page.locator('.toast', { hasText: text });
    await expect(line).toBeVisible();
    const box = (await line.boundingBox())!;
    expect(box.y + box.height, text).toBeLessThanOrEqual(384);
    expect(box.x + box.width, text).toBeLessThanOrEqual(600);
  }
});

test('F13b input row and hint footer do not overlap and fit the window', async ({ page }) => {
  await page.setViewportSize({ width: 600, height: 384 });
  for (const q of ['', '&mode=interactive']) {
    await page.goto(`/overlay.html?still=1&bg=dark&t=60&lang=ru&bare=1${q}`);
    await page.waitForSelector('.ans');
    await page.waitForSelector(q ? '.inp' : '.ans');
    const [above, foot] = await rects(page, q ? '.inp' : '.ans', '.foot');
    expect(above!.y + above!.height, 'row above the footer ends before it' + q).toBeLessThanOrEqual(foot!.y + 0.5);
    expect(foot!.y + foot!.height, 'footer inside window' + q).toBeLessThanOrEqual(384.5);
  }
});

test('New call popover always opens with the whole system, whatever settings or last_source hold', async ({ page }) => {
  for (const q of ['', '&last=app', '&src=system&last=app']) {
    await page.goto(`/main.html?lang=en${q}#/`);
    await page.locator('.side .nc button.btn.primary').click();
    await expect(page.locator('.np [data-source-value]')).toHaveAttribute('data-source-value', 'system');
  }
});

test('onboarding capture step: whatever is picked is saved, yet the New call popover still starts with the whole system', async ({ page }) => {
  await page.goto('/main.html?lang=en&fresh&ack#/onboarding/2');
  await page.waitForSelector('.win');
  await page.locator('.opt', { hasText: 'One app' }).click();
  await page.locator('.nav button.primary').click();
  await page.waitForTimeout(300);
  await page.evaluate(() => (location.hash = '#/'));
  await page.locator('.side .nc button.btn.primary').click();
  await expect(page.locator('.np [data-source-value]')).toHaveAttribute('data-source-value', 'system');
});

test('F10 (browser mock) streaming answer applies each delta exactly once', async ({ page }) => {
  await page.setViewportSize({ width: 600, height: 384 });
  await page.goto('/overlay.html?bg=dark&t=60&lang=ru&bare=1');
  const seen: string[] = [];
  for (let i = 0; i < 60; i++) {
    await page.waitForTimeout(100);
    const t = await page.locator('.ans .body').first().innerText().catch(() => '');
    if (t) seen.push(t);
  }
  const dup = seen.flatMap((t) => dupWords(t));
  expect(dup).toEqual([]);
});
