import { expect, test, type Page } from '@playwright/test';
import type { OverlayStore } from '../src/overlay/store.svelte';

const open = async (page: Page, query: string) => {
  await page.setViewportSize({ width: 600, height: 384 });
  await page.goto(`/overlay.html?still=1&expose=1&bare=1&${query}`);
  await page.waitForSelector('.ov');
};
const set = (page: Page, run: (s: OverlayStore) => void) => page.evaluate(`(${run.toString()})(window.__ovStore)`);

test('J8 a typed question survives holding the move and click keys', async ({ page }) => {
  await open(page, 'mode=interactive&lang=en');
  const input = page.locator('.inp input');
  await input.fill('what about the margin');
  for (const mode of ['moving', 'hover']) {
    await set(page, mode === 'moving' ? (s) => s.setMode('moving') : (s) => s.setMode('hover'));
    await expect(input).toHaveCount(0);
    await set(page, (s) => s.setMode('interactive'));
    await expect(input).toHaveValue('what about the margin');
  }
  await input.press('Enter');
  await expect(input).toHaveValue('');
});

test('J11 with Ctrl held, letting go away from a button does not press it', async ({ page }) => {
  await open(page, 'lang=en');
  await page.keyboard.down('Control');
  await expect(page.locator('.ov')).toHaveClass(/hover/);
  const stop = page.getByRole('button', { name: 'Stop', exact: true });
  const box = (await stop.boundingBox())!;
  const centre = [box.x + box.width / 2, box.y + box.height / 2] as const;
  await page.mouse.move(...centre);
  await page.mouse.down();
  await page.mouse.move(300, 200);
  await page.mouse.up();
  await page.waitForTimeout(200);
  await expect(page.locator('.ov')).not.toHaveClass(/idle/);
  await page.mouse.move(...centre);
  await page.mouse.down();
  await page.mouse.up();
  await expect(page.locator('.ov')).toHaveClass(/idle/);
});

const states: Record<string, (s: OverlayStore) => void> = {
  denied: (s) => (s.systemIssue = 'no_permission'),
  failed: (s) => (s.systemIssue = 'failed'),
  silent: (s) => (s.systemIssue = 'silent'),
  cut: (s) => {
    s.imagesSent = 2;
    s.cut = true;
  },
  code: (s) => {
    s.applyLlm({ type: 'start', req_id: 'c', qa_id: 'q' as never });
    s.applyLlm({ type: 'delta', req_id: 'c', text: 'Код [1]:\n~~~py\nx = nums[0]\ndef f(**kwargs):\n    return 2 ** 3 ** 2\n~~~' });
    s.applyLlm({ type: 'done', req_id: 'c', truncated: true, usage: null });
  },
};

for (const [name, run] of Object.entries(states))
  for (const lang of ['ru', 'en'])
    test(`${name} fits one line, ${lang}`, async ({ page }, info) => {
      for (const font of [12, 18]) {
        for (const bg of ['dark', 'light']) {
          await open(page, `lang=${lang}&font=${font}&t=25&bg=${bg}`);
          await set(page, run);
          await page.waitForTimeout(400);
          const clipped = await page.evaluate(() =>
            [...document.querySelectorAll<HTMLElement>('.foot .toast .lbl, .foot .tb, .ans .row .st')].filter((el) => {
              const b = el.getBoundingClientRect();
              return el.scrollWidth > el.clientWidth + 1 || b.right > 600 || el.getClientRects().length > 1 || b.height > 32;
            }).map((el) => el.textContent),
          );
          expect(clipped).toEqual([]);
          if (process.env.SHOTS) await page.screenshot({ path: `${process.env.SHOTS}/${info.project.name}-${name}-${lang}-${bg}-${font}.png` });
        }
      }
    });
