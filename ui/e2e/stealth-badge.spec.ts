import { expect, test } from '@playwright/test';
import { lintInPage, type Issue } from './lib/lint';

test.use({ viewport: { width: 1280, height: 800 }, timezoneId: 'UTC' });

const badge = (p: import('@playwright/test').Page) => p.getByTestId('stealth-badge');

test('badge is green «overlay hidden» when the guard is verified; the popover explains the check', async ({ page }) => {
  await page.goto('/main.html?lang=en#/');
  await expect(badge(page)).toHaveAttribute('data-level', 'safe');
  await expect(badge(page)).toContainText('overlay hidden, this window is visible');
  await badge(page).click();
  const pop = page.getByTestId('stealth-popover');
  await expect(pop).toContainText('excluded from screen capture');
  await expect(pop).toContainText('main Lowk window is not hidden');
  await expect(pop).not.toContainText('What to do.');
  const issues = ((await page.evaluate(lintInPage, { root: '[data-testid=stealth-popover]' })) as Issue[]).filter((i) => i.rule !== 'grid');
  expect(issues).toEqual([]);
  await page.keyboard.press('Escape');
  await expect(pop).toHaveCount(0);
});

test('badge is red «may be visible» when protection is degraded and tells what to do', async ({ page }) => {
  await page.goto('/main.html?lang=en&stealth=degraded#/');
  await expect(badge(page)).toHaveAttribute('data-level', 'risk');
  await expect(badge(page)).toContainText('may be visible');
  await badge(page).click();
  const pop = page.getByTestId('stealth-popover');
  await expect(pop).toContainText('not confirmed');
  await expect(pop).toContainText('What to do.');
  await pop.getByRole('button', { name: 'Check now' }).click();
  await expect(page.getByTestId('stealth-report')).toContainText('appeared in the capture');
  await expect(badge(page)).toHaveAttribute('data-level', 'risk');
});

test('a re-check that now passes turns the badge green (status event)', async ({ page }) => {
  await page.goto('/main.html?lang=en&stealth=flip#/');
  await expect(badge(page)).toHaveAttribute('data-level', 'risk');
  await badge(page).click();
  await page.getByTestId('stealth-popover').getByRole('button', { name: 'Check now' }).click();
  await expect(badge(page)).toHaveAttribute('data-level', 'safe');
});

test('unavailable protection reads as «may be visible» (never green)', async ({ page }) => {
  await page.goto('/main.html?lang=en&stealth=unavailable#/');
  await expect(badge(page)).toHaveAttribute('data-level', 'risk');
});

test('Russian labels and Windows variant (no permissions shortcut)', async ({ page }) => {
  await page.goto('/main.html?lang=ru&os=windows#/');
  await expect(badge(page)).toContainText('оверлей скрыт, это окно видно');
  await badge(page).click();
  await expect(page.getByTestId('stealth-popover').getByRole('button', { name: 'Разрешения' })).toHaveCount(0);
  await page.goto('/main.html?lang=ru&os=macos&stealth=degraded#/');
  await expect(badge(page)).toContainText('может быть виден');
});

test('the badge claims all of Lowk is hidden only while hide_main is on', async ({ page }) => {
  for (const [lang, overlayOnly, all, label] of [['en', 'overlay hidden, this window is visible', 'Lowk is hidden from screen share', 'Hide the main window from screen sharing'], ['ru', 'оверлей скрыт, это окно видно', 'Lowk скрыт от демонстрации', 'Скрывать главное окно от демонстрации']] as const) {
    for (const size of [{ width: 960, height: 640 }, { width: 1280, height: 800 }]) {
      await page.setViewportSize(size);
      await page.goto(`/main.html?lang=${lang}#/settings/general`);
      const toggle = page.getByRole('switch', { name: label });
      await expect(badge(page)).toHaveText(overlayOnly);
      await page.screenshot({ path: `e2e/out/badge-${lang}-${size.width}-overlay.png` });
      await toggle.click();
      await expect(badge(page)).toHaveText(all);
      await page.screenshot({ path: `e2e/out/badge-${lang}-${size.width}-all.png` });
      await toggle.click();
      await expect(badge(page)).toHaveText(overlayOnly);
      expect(await badge(page).locator('.lbl').evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
    }
  }
});

test('a main window the system cannot hide says that others see it', async ({ page }) => {
  for (const [lang, label, why] of [['en', 'others can see this window', 'others can see it'], ['ru', 'это окно видно другим', 'другие его видят']] as const) {
    await page.goto(`/main.html?lang=${lang}&mainRefused=1#/settings/general`);
    await expect(badge(page)).toHaveAttribute('data-level', 'risk');
    await expect(badge(page)).toHaveText(label);
    await badge(page).click();
    await expect(page.getByTestId('stealth-popover').getByRole('alert')).toContainText(why);
    await page.screenshot({ path: `e2e/out/badge-${lang}-main-refused.png` });
  }
});

test('the badge does not say the switch is off while it is on', async ({ page }) => {
  await page.goto('/main.html?lang=en&mainRefused=1#/settings/general');
  await page.getByRole('switch', { name: 'Hide the main window from screen sharing' }).click();
  await expect(badge(page)).toHaveText('may be visible');
  await badge(page).click();
  const alert = page.getByTestId('stealth-popover').getByRole('alert');
  await expect(alert).toContainText('so it was closed');
  await expect(alert).not.toContainText('switch is off');
});

test('the switch that shows the overlay in recordings works only during a call', async ({ page }) => {
  await page.goto('/main.html?lang=en#/settings/general');
  const toggle = page.getByRole('switch', { name: 'Show the overlay in screen recordings' });
  const hint = page.getByText('Works only during a call.');
  await expect(toggle).toBeDisabled();
  await expect(hint).toBeVisible();
  await page.evaluate(() => (location.hash = '#/'));
  await page.locator('.side .nc button.btn.primary').click();
  await page.getByTestId('start-listen').click();
  await page.locator('.np button.btn.primary').click();
  await page.waitForSelector('.recpill');
  await page.evaluate(() => (location.hash = '#/settings/general'));
  await expect(hint).toHaveCount(0);
  await expect(page.getByText('Turn on to make the overlay visible in screenshots and screen sharing. It is hidden by default.')).toBeVisible();
  await toggle.click();
  await expect(toggle).toBeChecked();
  await toggle.click();
  await expect(toggle).not.toBeChecked();
});

test('a check without a screen grab says the screen was not looked at', async ({ page }) => {
  await page.goto('/main.html?lang=en&pixels=skipped#/');
  await badge(page).click();
  await page.getByTestId('stealth-popover').getByRole('button', { name: 'Check now' }).click();
  await expect(page.getByTestId('stealth-report')).toContainText('was not checked');
  await expect(badge(page)).toHaveAttribute('data-level', 'safe');
});

test('in Russian the hint under the recordings switch during a call says what it does', async ({ page }) => {
  await page.goto('/main.html?lang=ru#/');
  await page.locator('.side .nc button.btn.primary').click();
  await page.getByTestId('start-listen').click();
  await page.locator('.np button.btn.primary').click();
  await page.waitForSelector('.recpill');
  await page.evaluate(() => (location.hash = '#/settings/general'));
  await expect(page.getByText('Включите, чтобы оверлей был виден в скриншотах и при показе экрана. По умолчанию он скрыт.')).toBeVisible();
  await expect(page.getByText('Работает только во время созвона.')).toHaveCount(0);
});
