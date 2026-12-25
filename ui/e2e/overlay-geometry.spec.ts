import { expect, test, type Page } from '@playwright/test';
import type { OverlayStore } from '../src/overlay/store.svelte';

async function open(page: Page, q: string) {
  await page.setViewportSize({ width: 600, height: 700 });
  await page.goto(`/overlay.html?${q}&still=1&expose=1&t=60&bare=1&bg=dark&lang=ru&mode=interactive`);
  await page.waitForSelector('.ov');
  await page.waitForTimeout(300);
}

const layout = (page: Page, l: object) =>
  page.evaluate((l) => {
    const s = Reflect.get(window, '__ovStore') as OverlayStore;
    s.layout = { bottom: false, limit: 664, own: null, height: 384, above: 0, inset: 0, revision: 0, ...l };
  }, l);

test('a layout older than the one on screen is ignored', async ({ page }) => {
  await open(page, 'scenario=assist');
  const shown = await page.evaluate(() => {
    const s = Reflect.get(window, '__ovStore') as OverlayStore;
    const next = { bottom: false, limit: 664, own: null, height: 300, above: 0, inset: 0, revision: 100 };
    s.layout = next;
    s.layout = { ...next, height: 600, revision: 99 };
    return s.layout?.revision;
  });
  expect(shown).toBe(100);
});

for (const [side, l] of [
  ['above', { bottom: true, inset: 316 }],
  ['below', { bottom: false, limit: 300 }],
] as const) {
  test(`a menu without room ${side} keeps its side, is capped and scrolls`, async ({ page }) => {
    await open(page, 'scenario=assist');
    await page.evaluate(() => Reflect.set(window, '__ovRoom', 20));
    await layout(page, { ...l, revision: 100 });
    await page.waitForTimeout(300);
    await page.locator('.head .tpl').click();
    const menu = page.getByRole('menu');
    const sides = new Set<boolean>();
    for (let i = 0; i < 12; i++) {
      sides.add(await menu.evaluate((m) => m.classList.contains('above')));
      await page.waitForTimeout(30);
    }
    expect([...sides]).toEqual([side === 'above']);
    const m = (await menu.boundingBox())!;
    const panel = (await page.locator('.ov').boundingBox())!;
    if (side === 'above') expect(m.y).toBeGreaterThanOrEqual(panel.y - 20);
    else expect(m.y + m.height).toBeLessThanOrEqual(panel.y + panel.height);
    expect(await menu.evaluate((e) => e.scrollHeight > e.clientHeight && getComputedStyle(e).overflowY === 'auto')).toBe(true);
    await menu.getByRole('menuitemradio').last().click();
    await expect(menu).toHaveCount(0);
  });
}

test('a resize starts from the panel height on screen', async ({ page }) => {
  await open(page, 'scenario=assist');
  await layout(page, { height: 600, revision: 100 });
  const shown = await page.locator('.ov').evaluate((e: HTMLElement) => e.offsetHeight);
  const edge = (await page.getByTestId('ov-resize').boundingBox())!;
  await page.mouse.move(edge.x + 10, edge.y + 4);
  await page.mouse.down();
  expect(await page.evaluate(() => Reflect.get(window, '__ovResize'))).toEqual([`start ${shown}`]);
  await page.mouse.up();
});

test('a release moves the window to where the pointer is before the drag ends', async ({ page }) => {
  await open(page, 'scenario=assist');
  const b = (await page.locator('.head .rec').boundingBox())!;
  await page.mouse.move(b.x + 5, b.y + 5);
  await page.mouse.down();
  await page.mouse.up();
  expect(await page.evaluate(() => Reflect.get(window, '__ovDrag'))).toEqual(['start', 'to', 'end']);
});

test('a header drag ends when the button is no longer held, even if its release was lost', async ({ page }) => {
  await open(page, 'scenario=assist');
  const b = (await page.locator('.head .rec').boundingBox())!;
  await page.evaluate(() => {
    for (const name of ['pointerup', 'lostpointercapture']) window.addEventListener(name, (e) => e.stopImmediatePropagation(), { capture: true, once: true });
  });
  await page.mouse.move(b.x + 5, b.y + 5);
  await page.mouse.down();
  await page.mouse.move(b.x + 15, b.y + 15);
  await page.mouse.up();
  await page.mouse.move(b.x + 40, b.y + 40);
  await page.mouse.move(b.x + 60, b.y + 60);
  const calls = await page.evaluate(() => Reflect.get(window, '__ovDrag') as string[]);
  expect(calls.filter((c) => c === 'end')).toHaveLength(1);
  expect(calls.at(-1)).toBe('end');
});

test('pressing the resize edge does not jump to a height from before the press', async ({ page }) => {
  await open(page, 'scenario=assist');
  await layout(page, { height: 500, revision: 100 });
  await page.waitForTimeout(400);
  await page.evaluate(() => {
    const s = Reflect.get(window, '__ovStore') as OverlayStore;
    s.panel = 300;
  });
  await page.waitForTimeout(400);
  const shown = await page.locator('.ov').evaluate((e: HTMLElement) => e.offsetHeight);
  const rz = (await page.getByTestId('ov-resize').boundingBox())!;
  await page.mouse.move(rz.x + rz.width / 2, rz.y + rz.height / 2);
  await page.mouse.down();
  await page.waitForTimeout(300);
  expect(await page.locator('.ov').evaluate((e: HTMLElement) => e.offsetHeight)).toBe(shown);
  await page.mouse.up();
});

test('a dragged pill gets its last position once, and stops following after the release', async ({ page }) => {
  await page.setViewportSize({ width: 600, height: 700 });
  await page.goto('/overlay.html?view=pill&still=1&bare=1&bg=dark&lang=ru');
  const b = (await page.locator('.pill').boundingBox())!;
  const [x, y] = [b.x + b.width / 2, b.y + b.height / 2];
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x + 20, y);
  await page.mouse.up();
  await page.mouse.move(x + 5, y);
  await page.mouse.move(x + 25, y);
  expect(await page.evaluate(() => Reflect.get(window, '__ovDrag'))).toEqual(['start', 'to', 'to', 'end']);
});
