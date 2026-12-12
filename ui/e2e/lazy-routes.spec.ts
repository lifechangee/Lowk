// Lazy main-window screens (src/main/lazy.ts): every code-split route still renders, a slow chunk shows a spinner only
// after 150 ms, a fast one never flashes, and a chunk that fails to load shows an error with a reload button.
// Mock IPC, chromium + webkit (the real app is WKWebView). In dev the chunks are the .svelte modules themselves.
import { expect, test, type Page } from '@playwright/test';

test.use({ viewport: { width: 1280, height: 800 }, locale: 'en-US', timezoneId: 'UTC' });

const ACME = '01JC8Z3K6Q9X2M4N7R5T0V0001';
const CALL = '01JC8Z3K6Q9X2M4N7R5T0V0101';
const DOC = '01JC8Z3K6Q9X2M4N7R5T0V0401';

const routes: { name: string; hash: string; query?: string; marker: (p: Page) => ReturnType<Page['locator']> }[] = [
  { name: 'settings', hash: '#/settings/general', marker: (p) => p.getByRole('tab').first() },
  { name: 'settings (providers)', hash: '#/settings/providers', marker: (p) => p.getByRole('tab', { name: /Providers|AI/ }).first() },
  { name: 'onboarding', hash: '#/onboarding/0', query: '&fresh', marker: (p) => p.locator('.nav button').first() },
  { name: 'folder', hash: `#/folder/${ACME}`, marker: (p) => p.getByRole('tab', { name: /Documents/ }) },
  { name: 'call', hash: `#/call/${CALL}`, marker: (p) => p.getByRole('tab', { name: 'Transcript' }) },
  { name: 'Run result', hash: `#/call/${CALL}`, query: '&callScenario=run', marker: (p) => p.getByRole('tab', { name: 'Meeting summary' }) },
  { name: 'Assist review', hash: `#/call/${CALL}`, query: '&callScenario=assist', marker: (p) => p.getByRole('tab', { name: 'Question review' }) },
  { name: 'document', hash: `#/doc/${DOC}`, marker: (p) => p.getByTestId('doc-pages') },
  { name: 'search', hash: '#/search?q=budget', marker: (p) => p.getByTestId('search-filters') },
];

for (const r of routes) {
  test(`lazy route renders: ${r.name}`, async ({ page }) => {
    await page.goto(`/main.html?lang=en${r.query ?? ''}${r.hash}`);
    await expect(r.marker(page)).toBeVisible();
    await expect(page.getByTestId('lazy-error')).toHaveCount(0);
  });
}

test('lazy overlay screens: the ⌘K palette loads on first use', async ({ page }) => {
  await page.goto('/main.html?lang=en');
  await expect(page.getByTestId('palette')).toHaveCount(0);
  await page.keyboard.press('ControlOrMeta+k');
  await expect(page.getByTestId('palette')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.getByTestId('palette')).toBeHidden();
});

test('lazy tour: «?» in the sidebar offers and opens the tour', async ({ page }) => {
  await page.goto('/main.html?lang=en');
  await expect(page.getByTestId('tour-open')).toBeVisible();
  await page.getByTestId('tour-open').click();
  await expect(page.getByTestId('tour-card')).toBeVisible();
  await expect(page.getByTestId('tour-progress')).toHaveText('1 / 6');
});

test('a fast chunk shows no spinner; a slow one shows it only after 150 ms, then the screen', async ({ page }) => {
  await page.goto('/main.html?lang=en#/');
  // slow: hold the settings chunk for 700 ms
  await page.route('**/settings/SettingsView.svelte*', async (route) => { await new Promise((r) => setTimeout(r, 700)); await route.continue(); });
  await page.evaluate(() => { location.hash = '#/settings/general'; });
  await page.waitForTimeout(60);
  await expect(page.getByTestId('lazy-loading')).toHaveCount(0); // under 150 ms: nothing
  await expect(page.getByTestId('lazy-loading')).toBeVisible({ timeout: 2000 });
  await expect(page.getByRole('tab').first()).toBeVisible({ timeout: 5000 });
  await expect(page.getByTestId('lazy-loading')).toHaveCount(0);
  // the screen is now cached: leaving and coming back renders at once, without a spinner
  await page.evaluate(() => { location.hash = '#/'; });
  await page.evaluate(() => { location.hash = '#/settings/hotkeys'; });
  await expect(page.getByRole('tab').first()).toBeVisible();
  await expect(page.getByTestId('lazy-loading')).toHaveCount(0);
});

test('a chunk that fails to load shows an error with a reload button, and the rest of the app keeps working', async ({ page }) => {
  await page.goto('/main.html?lang=en#/');
  await page.route('**/workspace/CallPage.svelte*', (route) => route.abort());
  await page.evaluate((h) => { location.hash = h; }, `#/call/${CALL}`);
  const err = page.getByTestId('lazy-error');
  await expect(err).toBeVisible();
  await expect(err.getByRole('button', { name: 'Reload' })).toBeVisible();
  // the shell is alive: another route still opens
  await page.evaluate(() => { location.hash = '#/settings/general'; });
  await expect(page.getByRole('tab').first()).toBeVisible();
});
