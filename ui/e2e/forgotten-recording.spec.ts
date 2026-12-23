import { expect, test } from '@playwright/test';

test('the main window warns while the app audio is lost and says why the call was stopped', async ({ page }) => {
  await page.goto('/main.html');
  await expect(page.locator('.tb')).toBeVisible();
  const set = (patch: object) => page.evaluate(async (p) => {
    const path = '/src/main/state.svelte.ts';
    Object.assign((await import(path)).session, p);
  }, patch);

  await set({ phase: 'recording', audioLost: true });
  await expect(page.getByTestId('audio-lost')).toContainText('60');

  await set({ phase: 'idle', audioLost: false, autoStop: 'saved' });
  await expect(page.getByTestId('audio-lost')).toHaveCount(0);
  await expect(page.getByTestId('auto-stopped')).toBeVisible();
  await page.getByTestId('auto-stopped').getByRole('button').click();
  await expect(page.getByTestId('auto-stopped')).toHaveCount(0);
});
