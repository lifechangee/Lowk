import { expect, test } from '@playwright/test';

test.use({ viewport: { width: 1100, height: 800 }, locale: 'en-US', timezoneId: 'UTC' });

const CALL = '01JC8Z3K6Q9X2M4N7R5T0V0101';
const code = `def two_sum(nums, target):\n    seen = {}\n    for i, x in enumerate(nums):\n        if target - x in seen:\n            return [seen[target - x], i]  # ${'a long remark '.repeat(12)}`;

test('code in a saved answer keeps its indentation and scrolls sideways', async ({ page }) => {
  await page.addInitScript((answer) => Object.assign(window, { __lowkMockAnswer: answer }), `Use a **map**:\n\`\`\`py\n${code}\n\`\`\`\nOne pass.`);
  await page.goto(`/main.html?lang=en#/call/${CALL}`);
  for (const tab of [null, /AI questions/]) {
    if (tab) await page.getByRole('tab', { name: tab }).click();
    const pre = page.locator('.doc pre').first();
    await expect(pre).toBeVisible();
    expect(await pre.evaluate((e) => (e as HTMLElement).innerText)).toBe(code);
    expect(await pre.evaluate((e) => e.scrollWidth > e.clientWidth && getComputedStyle(e).whiteSpace === 'pre')).toBe(true);
    expect(await page.locator('.doc').evaluate((e) => e.scrollWidth <= e.clientWidth)).toBe(true);
  }
});
