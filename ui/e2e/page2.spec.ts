import { expect, test, type Page } from '@playwright/test';

const open = (page: Page, hash: string, query = '') => page.goto(`/main.html?lang=en${query}${hash}`);

const patchApi = (page: Page, code: string) =>
  page.evaluate(async (body) => {
    const { api, CommandError } = await import('/src/main/api/index.ts');
    new Function('api', 'CommandError', body)(api, CommandError);
  }, code);

const startCall = async (page: Page) => {
  await page.locator('.side .nc button.btn.primary').click();
  await page.getByTestId('start-listen').click();
  await page.locator('.np button.btn.primary').click();
  await expect(page.locator('.recpill')).toBeVisible();
};

test('a page asked for while the window was starting is opened', async ({ page }) => {
  await open(page, '#/', '&nav=settings:hotkeys');
  await expect(page).toHaveURL(/#\/settings\/hotkeys/);
});
