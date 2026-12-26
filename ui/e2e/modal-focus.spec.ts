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

test('Escape closes only the dialog on top', async ({ page }) => {
  await page.goto('/main.html?lang=en#/home');
  await page.getByRole('button', { name: 'New folder' }).first().click();
  await page.keyboard.press('ControlOrMeta+k');
  await expect(page.getByRole('dialog')).toHaveCount(2);
  await page.keyboard.press('Escape');
  await expect(page.getByRole('dialog')).toHaveCount(1);
  await page.keyboard.press('Escape');
  await expect(page.getByRole('dialog')).toHaveCount(0);
});

for (const item of ['Rename', 'Delete folder']) {
  test(`after ${item} from a folder menu and Escape the focus is on the folder row`, async ({ page }) => {
    await page.goto('/main.html?lang=en#/home');
    const row = page.getByTestId('folder-row').first();
    await row.hover();
    await row.getByTestId('folder-row-menu').click();
    await page.getByRole('menuitem', { name: item }).click();
    await page.mouse.move(700, 400);
    await expect(page.getByRole('dialog')).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(row.getByRole('link')).toBeFocused();
  });
}

test('Escape in "Other…" from the new-call popover keeps the popover and the choices', async ({ page }) => {
  await page.goto('/main.html?lang=en#/home');
  await page.locator('.side .nc button.btn.primary').click();
  const np = page.locator('.np');
  await np.getByTestId('start-listen').click();
  const source = np.getByRole('button', { name: 'Audio source' });
  await source.click();
  await np.getByRole('option', { name: 'Other…' }).click();
  await expect(page.getByRole('dialog', { name: 'Choose an app' })).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('dialog', { name: 'Choose an app' })).toBeHidden();
  await expect(np.getByTestId('start-listen')).toHaveAttribute('aria-pressed', 'true');
  await expect(source).toBeFocused();
  await source.click();
  await page.keyboard.press('Escape');
  await expect(np.getByRole('listbox')).toHaveCount(0);
  await expect(np).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(np).toHaveCount(0);
});

test('after "Other…" in Settings and Escape the focus is on the source control', async ({ page }) => {
  await page.goto('/main.html?lang=en#/settings/general');
  const source = page.getByRole('button', { name: 'Default audio source' });
  await source.click();
  await page.getByRole('option', { name: 'Other…' }).click();
  await expect(page.getByRole('dialog')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(source).toBeFocused();
});
