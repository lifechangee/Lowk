import { expect, test, type Page } from '@playwright/test';
import type { OverlayStore } from '../src/overlay/store.svelte';
import { screenFromClient } from './lib/screen';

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

async function openMenu(page: Page, room: number, l: object, styles = 0) {
  await open(page, 'scenario=assist');
  await page.evaluate(
    ([room, styles]) => {
      Reflect.set(window, '__ovRoom', room);
      Reflect.set(window, '__ovFitLate', 50);
      const s = Reflect.get(window, '__ovStore') as OverlayStore;
      const one = s.templates[0]!;
      if (styles) s.templates = Array.from({ length: styles }, (_, i) => (i ? { ...one, id: `own-${i}` } : one));
    },
    [room, styles] as const,
  );
  await layout(page, { ...l, revision: 100 });
  await page.waitForTimeout(300);
  const before = (await page.locator('.ov').boundingBox())!;
  await page.locator('.head .tpl').click();
  const menu = page.getByRole('menu');
  const sides = new Set<boolean>();
  const look = async () => {
    let seen = 0;
    for (let i = 0; i < 6; i++) {
      await page.waitForTimeout(30);
      const above = await menu.evaluate((m) => (m.classList.contains('unplaced') ? null : m.classList.contains('above')));
      if (above === null) continue;
      sides.add(above);
      seen++;
    }
    expect(seen).toBeGreaterThan(0);
  };
  await look();
  await expect(menu).toHaveCSS('opacity', '1');
  const shown = {
    before,
    m: (await menu.boundingBox())!,
    panel: (await page.locator('.ov').boundingBox())!,
    scrolls: await menu.evaluate((e) => e.scrollHeight > e.clientHeight && getComputedStyle(e).overflowY === 'auto'),
  };
  await page.evaluate(() => {
    Reflect.set(window, '__ovRoom', 2000);
    const s = Reflect.get(window, '__ovStore') as OverlayStore;
    s.layout = { ...s.layout!, above: 0, revision: s.layout!.revision + 1 };
  });
  await look();
  expect(sides.size).toBe(1);
  return {
    ...shown,
    above: [...sides][0],
    pick: async () => {
      await menu.getByRole('menuitemradio').last().click();
      await expect(menu).toHaveCount(0);
    },
  };
}

test('a bottom panel with no room above opens the whole menu below, inside the panel', async ({ page }) => {
  const r = await openMenu(page, 20, { bottom: true });
  expect(r.above).toBe(false);
  expect(r.scrolls).toBe(false);
  expect(r.m.y + r.m.height).toBeLessThanOrEqual(r.panel.y + r.panel.height);
  await r.pick();
});

test('a low bottom panel with room above opens the whole menu above and does not move', async ({ page }) => {
  const r = await openMenu(page, 500, { bottom: true });
  expect(r.above).toBe(true);
  expect(r.scrolls).toBe(false);
  expect(r.panel).toEqual(r.before);
  await r.pick();
});

for (const [side, room, l] of [
  ['above', 340, { bottom: true, limit: 300 }],
  ['below', 100, { bottom: true, limit: 300 }],
  ['below', 20, { bottom: false, limit: 300 }],
] as const) {
  test(`a menu that fits neither way takes the larger side ${side} and scrolls, bottom ${l.bottom}`, async ({ page }) => {
    const r = await openMenu(page, room, l, 20);
    expect(r.above).toBe(side === 'above');
    expect(r.scrolls).toBe(true);
    if (side === 'below') expect(r.m.y + r.m.height).toBeLessThanOrEqual(r.panel.y + r.panel.height);
    await r.pick();
  });
}

for (const fail of ['reject', 'hang', 'ignore']) {
  test(`the list still shows below when the room cannot be asked: ${fail}`, async ({ page }) => {
    await open(page, 'scenario=assist');
    await layout(page, { bottom: true, revision: 100 });
    await page.waitForTimeout(300);
    await page.evaluate((fail) => Reflect.set(window, '__ovFitFail', fail), fail);
    await page.locator('.head .tpl').click();
    const menu = page.getByRole('menu');
    await expect(menu).toHaveCSS('opacity', '1');
    await expect(menu).not.toHaveClass(/above/);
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
  const panel = page.locator('.ov');
  const shown = await panel.evaluate((e: HTMLElement) => e.offsetHeight);
  await page.evaluate(() => {
    const s = Reflect.get(window, '__ovStore') as OverlayStore;
    s.layout = { ...s.layout!, height: 600 };
    document.querySelector('[data-testid="ov-resize"]')!.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, button: 0, pointerId: 1 }));
  });
  await page.waitForTimeout(300);
  expect(await panel.evaluate((e: HTMLElement) => e.offsetHeight)).toBe(shown);
});

test('a dragged pill gets its last position once, and stops following after the release', async ({ page }) => {
  await screenFromClient(page);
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
