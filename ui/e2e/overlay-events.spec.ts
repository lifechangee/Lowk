import { expect, test, type Page } from '@playwright/test';
import type { OverlayStore } from '../src/overlay/store.svelte';

const LONG = Array.from({ length: 14 }, (_, i) => `Абзац ${i}: выручка выросла на 18% к прошлому кварталу, маржа тоже.`).join('\n\n');
const CODE = `Скажите: считаем по шагам.\n\n\`\`\`js\n${Array.from({ length: 24 }, (_, i) => `const value${i} = ${i};`).join('\n')}\n\`\`\``;

async function open(page: Page, q: string) {
  await page.setViewportSize({ width: 600, height: 800 });
  await page.goto(`/overlay.html?${q}&still=1&expose=1&t=60&bare=1&bg=dark&lang=ru&scenario=assist`);
  await page.waitForSelector('.ov');
  await page.waitForTimeout(300);
}

const store = <T>(page: Page, run: (s: OverlayStore, arg: T) => void, arg?: T) =>
  page.evaluate(`(${run.toString()})(window.__ovStore, ${JSON.stringify(arg ?? null)})`);

const answer = async (page: Page, id: string, text: string, template?: string) => {
  await store(
    page,
    (s, a: { id: string; text: string; template?: string }) => {
      s.applyLlm({ type: 'start', req_id: a.id, qa_id: a.id as never });
      if (a.template) s.applyLlm({ type: 'meta', req_id: a.id, template_id: a.template, images: 0 } as never);
      s.applyLlm({ type: 'delta', req_id: a.id, seq: 0, text: a.text });
      s.applyLlm({ type: 'done', req_id: a.id, truncated: false, usage: null });
    },
    { id, text, template },
  );
  await page.waitForTimeout(400);
};

const height = (page: Page) => page.locator('.ov').evaluate((e: HTMLElement) => e.offsetHeight);
const fits = (page: Page) => page.evaluate(() => (Reflect.get(window, '__ovFit') as number[] | undefined) ?? []);
const late = (page: Page) => page.evaluate(() => Reflect.set(window, '__ovFitLate', 200));

test('the window shrinks when the panel has finished easing, however long that takes', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'no-preference' });
  await open(page, 'mode=passive');
  await answer(page, 'a', LONG);
  await page.waitForTimeout(400);
  await page.addStyleTag({ content: '.ov.easing { transition: height 2s linear !important }' });
  await page.evaluate(() => Reflect.set(window, '__ovFit', []));
  await answer(page, 'b', 'Да.');
  await page.waitForTimeout(800);
  expect(await fits(page)).toEqual([]);
  await expect.poll(() => fits(page), { timeout: 3000 }).toEqual([240]);
});

const easing = (page: Page) => page.locator('.ov').evaluate((e) => e.getAnimations().some((a) => 'transitionProperty' in a && a.transitionProperty === 'height' && a.playState === 'running'));
const finish = (page: Page) => page.locator('.ov').evaluate((e) => e.getAnimations().forEach((a) => a.finish()));
const slow = (page: Page) => page.addStyleTag({ content: '.ov { transition-duration: 30s !important }' });

async function easesUnderCtrl(page: Page, menus: number) {
  await expect.poll(() => easing(page)).toBe(true);
  await expect(page.locator('.ov')).toHaveAttribute('data-mode', 'hover');
  await expect(page.locator('.menu')).toHaveCount(menus);
}

test('the style menu under Ctrl eases the height both ways, and the next press of Ctrl ends an easing at once', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'no-preference' });
  await open(page, 'mode=hover');
  await late(page);
  await slow(page);
  const small = await height(page);
  await page.keyboard.down('Control');
  await page.locator('.head .tpl').click();
  await easesUnderCtrl(page, 1);
  await finish(page);
  const tall = await height(page);
  expect(tall).toBeGreaterThan(small);
  await page.getByRole('menuitemradio').first().click();
  await easesUnderCtrl(page, 0);
  await finish(page);
  expect(await height(page)).toBe(small);
  await page.keyboard.up('Control');
  await answer(page, 'a', LONG);
  expect(await easing(page)).toBe(true);
  await page.keyboard.down('Control');
  await expect(page.locator('.ov')).toHaveAttribute('data-mode', 'hover');
  expect(await easing(page)).toBe(false);
  expect(await height(page)).toBeGreaterThan(tall);
  await page.keyboard.up('Control');
});

for (const { name, text, template, shorten } of [
  { name: 'answer', text: LONG, template: undefined, shorten: (s: OverlayStore) => (s.said = 1) },
  { name: 'code', text: CODE, template: 'livecode', shorten: (s: OverlayStore) => s.setCodeLine(5) },
]) {
  test(`the whole ${name} asked for under Ctrl grows to its full height and back`, async ({ page }) => {
    await open(page, 'mode=passive');
    await answer(page, 'a', text, template);
    const whole = await height(page);
    await store(page, shorten);
    await expect.poll(() => height(page)).toBeLessThan(whole);
    const short = await height(page);
    await expect.poll(async () => (await fits(page)).at(-1)).toBe(short);
    await page.emulateMedia({ reducedMotion: 'no-preference' });
    await late(page);
    await page.keyboard.down('Control');
    await slow(page);
    await page.getByTestId('ans-more').click();
    await easesUnderCtrl(page, 0);
    await finish(page);
    expect(await height(page)).toBe(whole);
    await page.getByTestId('ans-more').click();
    await easesUnderCtrl(page, 0);
    await finish(page);
    expect(await height(page)).toBe(short);
    await page.keyboard.up('Control');
  });
}

test('nothing changes size while the user types, including when an answer ends', async ({ page }) => {
  await open(page, 'mode=interactive');
  const small = await height(page);
  await page.locator('.inp input').fill('а что с маржой');
  await answer(page, 'a', LONG);
  expect(await height(page)).toBe(small);
  await page.locator('.inp input').fill('');
  await expect.poll(() => height(page)).toBeGreaterThan(small);
});

test('nothing changes size while Ctrl is held, but a button the user clicks does', async ({ page }) => {
  await open(page, 'mode=hover');
  const small = await height(page);
  await answer(page, 'a', LONG);
  expect(await height(page)).toBe(small);
  await page.locator('.head .tpl').click();
  await expect.poll(() => height(page)).toBeGreaterThan(small);
});

test('a new request leaves the short reading window short until its answer arrives', async ({ page }) => {
  await open(page, 'mode=passive');
  await answer(page, 'a', LONG);
  const full = await height(page);
  await store(page, (s) => (s.said = 1));
  await expect.poll(() => height(page)).toBeLessThan(full);
  const short = await height(page);
  await store(page, (s) => s.applyLlm({ type: 'start', req_id: 'n', qa_id: 'q-n' as never }));
  await page.waitForTimeout(400);
  expect(await height(page)).toBe(short);
  await store(page, (s) => s.applyLlm({ type: 'delta', req_id: 'n', seq: 0, text: 'Да.' }));
  await page.waitForTimeout(400);
  expect(await height(page)).toBeGreaterThanOrEqual(320);
  expect(await height(page)).toBeLessThanOrEqual(Math.max(320, short));
});

test('code lines are buttons: keyboard and Ctrl click move the mark', async ({ page }) => {
  await open(page, 'mode=hover');
  await answer(page, 'c', CODE, 'livecode');
  const lines = page.locator('.ans button.cl');
  await expect(lines).toHaveCount(24);
  await lines.nth(3).focus();
  await page.keyboard.press('Space');
  await expect(lines.nth(3)).toHaveClass(/now/);
  await lines.nth(5).click({ modifiers: ['Control'] });
  await expect(lines.nth(5)).toHaveClass(/now/);
});

test('the style menu is driven by arrows, and Escape closes it before leaving the input', async ({ page }) => {
  await open(page, 'mode=interactive');
  await page.locator('.head .tpl').press('Enter');
  const items = page.getByRole('menuitemradio');
  await expect(page.locator('.menu .sel')).toBeFocused();
  await page.keyboard.press('Home');
  await expect(items.first()).toBeFocused();
  await page.keyboard.press('ArrowDown');
  await expect(items.nth(1)).toBeFocused();
  await page.keyboard.press('ArrowUp');
  await page.keyboard.press('ArrowUp');
  await expect(items.last()).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('menu')).toHaveCount(0);
  await expect(page.locator('.head .tpl')).toBeFocused();
  await expect(page.locator('.ov')).toHaveAttribute('data-mode', 'interactive');
});

test('with reduced motion the window shrinks without waiting for any easing', async ({ page }) => {
  await open(page, 'mode=passive');
  await answer(page, 'a', LONG);
  await answer(page, 'b', 'Да.');
  await expect.poll(async () => (await fits(page)).at(-1), { timeout: 1000 }).toBe(240);
});

test('a click that changed nothing does not let a later answer resize under Ctrl', async ({ page }) => {
  await open(page, 'mode=hover');
  const small = await height(page);
  await page.locator('.head .rec').click();
  await page.waitForTimeout(100);
  await answer(page, 'a', LONG);
  expect(await height(page)).toBe(small);
});

test('a code block is one tab stop, and arrows walk and scroll its lines', async ({ page }) => {
  await open(page, 'mode=hover');
  await answer(page, 'c', CODE, 'livecode');
  const lines = page.locator('.ans button.cl');
  await expect(page.locator('.ans button.cl[tabindex="0"]')).toHaveCount(1);
  await lines.first().focus();
  await page.keyboard.press('ArrowDown');
  await expect(lines.nth(1)).toBeFocused();
  await page.keyboard.press('End');
  await expect(lines.nth(23)).toBeFocused();
  await expect(lines.nth(23)).toBeInViewport();
  await page.keyboard.press('Space');
  await expect(lines.nth(23)).toHaveAttribute('tabindex', '0');
  await expect(lines.first()).toHaveAttribute('tabindex', '-1');
});

test('losing the window ends a header drag', async ({ page }) => {
  await open(page, 'mode=interactive');
  const b = (await page.locator('.head .rec').boundingBox())!;
  await page.mouse.move(b.x + 5, b.y + 5);
  await page.mouse.down();
  await page.evaluate(() => window.dispatchEvent(new Event('blur')));
  expect(await page.evaluate(() => Reflect.get(window, '__ovDrag'))).toEqual(['start', 'end']);
  await page.mouse.up();
});

test('Escape in the question field closes the style menu and leaves the input open', async ({ page }) => {
  await open(page, 'mode=interactive');
  await page.locator('.head .tpl').click();
  await page.locator('.inp input').focus();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('menu')).toHaveCount(0);
  await expect(page.locator('.ov')).toHaveAttribute('data-mode', 'interactive');
});

test('a menu closed while a question is typed gives its room back', async ({ page }) => {
  await open(page, 'mode=interactive');
  await page.locator('.inp input').fill('а что с маржой');
  await page.waitForTimeout(400);
  const before = await height(page);
  await store(page, (s) => (s.menuOpen = true));
  await expect.poll(() => height(page)).toBeGreaterThan(before);
  await store(page, (s) => (s.menuOpen = false));
  await expect.poll(() => height(page)).toBe(before);
});
