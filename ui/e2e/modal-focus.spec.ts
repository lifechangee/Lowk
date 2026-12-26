import { expect, test, type Page } from '@playwright/test';

test.use({ viewport: { width: 1280, height: 800 }, locale: 'en-US', timezoneId: 'UTC' });

const inside = (page: Page) => page.evaluate(() => !!document.activeElement?.closest('[role=dialog]'));

async function tabAround(page: Page, key: 'Tab' | 'Shift+Tab') {
  for (let i = 0; i < 8; i++) {
    await page.keyboard.press(key);
    expect(await inside(page)).toBe(true);
  }
}

test('a dialog takes the keyboard, keeps Tab inside and gives the focus back', async ({ page }) => {
  await page.goto('/main.html?lang=en#/settings/about');
  const opener = page.getByRole('button', { name: /licen/i }).first();
  await opener.focus();
  await page.keyboard.press('Enter');
  const dialog = page.getByRole('dialog');
  await expect(dialog).toBeFocused();
  await tabAround(page, 'Tab');
  await tabAround(page, 'Shift+Tab');
  await page.keyboard.press('Escape');
  await expect(dialog).toBeHidden();
  await expect(opener).toBeFocused();
});

test('a dialog leaves the focus in the field it opens with', async ({ page }) => {
  await page.goto('/main.html?lang=en#/home');
  const plus = page.getByRole('button', { name: 'New folder' }).first();
  await plus.focus();
  await page.keyboard.press('Enter');
  const name = page.getByRole('dialog').getByRole('textbox', { name: 'Folder name' });
  await expect(name).toBeFocused();
  await tabAround(page, 'Tab');
  await page.keyboard.press('Escape');
  await expect(plus).toBeFocused();
  await page.keyboard.press('ControlOrMeta+k');
  await expect(page.getByTestId('palette').getByRole('textbox')).toBeFocused();
  await tabAround(page, 'Tab');
  await page.keyboard.press('Escape');
  await expect(plus).toBeFocused();
});
