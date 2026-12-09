// «Итоги встречи»: the Run result of a call (decisions, tasks, open questions, pinned items), «Копировать для чата»,
// the «Зафиксировать» bind in the hotkeys settings and its overlay hint / toast. Mock IPC.
import { expect, test } from '@playwright/test';
import type { OverlayStore } from '../src/overlay/store.svelte';

// the mock summary follows the call's language: call 1 is Russian, call 3 («Weekly sync») English
const CALL = { ru: '01JC8Z3K6Q9X2M4N7R5T0V0101', en: '01JC8Z3K6Q9X2M4N7R5T0V0103' } as const;
const SHOTS = '/private/tmp/claude-501/s/025459540078/scratchpad/p6-shots';
const T = {
  ru: { tab: 'Итоги встречи', chat: 'Копировать для чата', pinned: 'Зафиксировано', summary: 'Саммари', head: ['Решения', 'Задачи', 'Открытые вопросы'], hk: 'Зафиксировать', pinHint: 'Зафиксировать' },
  en: { tab: 'Meeting summary', chat: 'Copy for chat', pinned: 'Pinned', summary: 'Summary', head: ['Decisions', 'Tasks', 'Open questions'], hk: 'Pin moment', pinHint: 'Pin' },
} as const;

for (const lang of ['ru', 'en'] as const) {
  const t = T[lang];
  test.describe(`run summary (${lang})`, () => {
    test('a Run call shows sections, pinned items marked, and copies chat text', async ({ page }) => {
      await page.addInitScript(() => {
        Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: (s: string) => { (window as unknown as { __copied: string }).__copied = s; return Promise.resolve(); } } });
      });
      await page.setViewportSize({ width: 1200, height: 900 });
      await page.goto(`/main.html?lang=${lang}&callScenario=run#/call/${CALL[lang]}`);
      const tab = page.getByRole('tab', { name: t.tab });
      await expect(tab).toBeVisible();
      await expect(page.getByRole('tab', { name: t.summary, exact: true })).toHaveCount(0);
      await tab.click();
      const box = page.getByTestId('summary-tab');
      await expect(box.getByTestId('meeting-section')).toHaveCount(3);
      await expect(box.getByTestId('meeting-section').locator('h3')).toHaveText([...t.head]);
      await expect(box.getByTestId('meeting-item')).toHaveCount(7);
      // exactly the two pinned items are marked, and each carries its moment
      const pinned = box.locator('[data-testid=meeting-item][data-pinned=true]');
      await expect(pinned).toHaveCount(2);
      await expect(pinned.first()).toContainText(t.pinned);
      await expect(pinned.first().getByTestId('meeting-jump')).toHaveText('00:05:05');
      // tasks: who in bold, deadline shown
      await expect(box.getByTestId('meeting-who').first()).toBeVisible();
      await expect(box.getByTestId('meeting-due')).toHaveCount(1);
      await page.screenshot({ path: `${SHOTS}/run-result-${lang}.png` });

      await box.getByRole('button', { name: t.chat }).click();
      const copied = await page.evaluate(() => (window as unknown as { __copied: string }).__copied);
      expect(copied.split('\n')[0]).toContain(t.tab);
      expect(copied).not.toMatch(/\*\*|##/);
      for (const h of t.head) expect(copied).toContain(`\n${h}\n`);
      expect(copied).toMatch(/\n• /);
      // «who — what — deadline»
      expect(copied).toMatch(lang === 'ru' ? /• Партнёрская команда — .* — до конца месяца/ : /• Partner team — .* — end of the month/);
      expect(copied).not.toContain(lang === 'ru' ? '(зафиксировано' : '(pinned');

      // the pinned moment opens the transcript where it was pressed
      await pinned.first().getByTestId('meeting-jump').click();
      await expect(page.locator('.ln.hit')).toBeVisible();
    });

    test('Listen and unmarked calls keep the summary tab', async ({ page }) => {
      for (const q of ['callScenario=listen&', '']) {
        await page.goto(`/main.html?lang=${lang}&${q}#/call/${CALL[lang]}`);
        await expect(page.getByRole('tab', { name: t.summary, exact: true })).toBeVisible();
        await expect(page.getByRole('tab', { name: t.tab })).toHaveCount(0);
      }
    });

    test('the hotkeys settings list the unbound «pin» action with its hint', async ({ page }) => {
      await page.setViewportSize({ width: 1200, height: 900 });
      await page.goto(`/main.html?lang=${lang}#/settings/hotkeys`);
      const row = page.locator('[data-slot=pin_moment]');
      await expect(row).toBeVisible();
      await expect(row).toContainText(t.hk);
      await expect(row.getByText(lang === 'ru' ? 'последняя минута' : 'last minute')).toBeVisible();
      await row.scrollIntoViewIfNeeded();
      await row.screenshot({ path: `${SHOTS}/hotkey-row-${lang}.png` });
    });
  });

  test.describe(`run overlay (${lang})`, () => {
    test.use({ viewport: { width: 600, height: 384 }, locale: 'en-US', timezoneId: 'UTC' });
    test('the Run overlay hints the bind once it has a key, and shows the toast', async ({ page }) => {
      await page.goto(`/overlay.html?still=1&expose=1&t=60&lang=${lang}&bare=1&bg=dark&scenario=run`);
      await page.waitForSelector('.foot');
      await expect(page.locator('.hints kbd', { hasText: 'Ctrl+Shift+P' })).toHaveCount(0);
      await page.evaluate(() => {
        const s = (window as unknown as { __ovStore: OverlayStore }).__ovStore;
        s.keysOverride = { ...s.keys, pin: 'Ctrl+Shift+P' };
        s.flash(s.lang === 'ru' ? 'Зафиксировано' : 'Pinned');
      });
      await expect(page.locator('.hints kbd', { hasText: 'Ctrl+Shift+P' })).toBeVisible();
      await expect(page.locator('.hints').filter({ hasText: t.pinHint }).first()).toBeVisible();
      await expect(page.locator('.toast')).toHaveText(t.pinned);
      await page.screenshot({ path: `${SHOTS}/overlay-pin-${lang}.png` });
    });
  });
}
