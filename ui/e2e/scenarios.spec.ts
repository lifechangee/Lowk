import { expect, test } from '@playwright/test';

for (const lang of ['ru', 'en'] as const) {
  test(`scenario start from the new call popover (${lang})`, async ({ page }) => {
    await page.goto(`/main.html?lang=${lang}#/`);
    await page.locator('.side .nc button.btn.primary').click();
    const start = page.locator('.np button.btn.primary');
    await expect(start).toBeDisabled();
    await page.getByTestId('start-assist').click();
    await expect(start).toBeEnabled();
    await start.click();
    await expect(page.locator('.recpill')).toBeVisible();

  });
}

for (const [scenario, style] of [['listen', 'Объясни'], ['assist', 'Кратко ответить'], ['run', 'Что сказать?']] as const) {
  test(`the overlay style menu ticks the style really used (${scenario})`, async ({ page }) => {
    await page.goto(`/overlay.html?still=1&bare=1&mode=interactive&lang=ru&scenario=${scenario}`);
    await page.locator('.head .tpl').click();
    await expect(page.getByRole('menuitemradio', { checked: true })).toHaveText(`✓ ${style}`);
    await expect(page.getByRole('menuitemradio').nth(1)).toContainText('Лайвкодинг');
  });
}
