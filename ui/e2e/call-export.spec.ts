import { expect, test } from '@playwright/test';

const CALL = '01JC8Z3K6Q9X2M4N7R5T0V0101';

test('Export in the call menu saves the call file and says so', async ({ page }) => {
  await page.goto(`/main.html#/call/${CALL}`);
  await page.evaluate(async () => {
    const path = '/src/main/api/index.ts';
    const { api } = await import(path);
    Reflect.set(window, 'exported', []);
    api.callExport = async (id: string, dest: string) => { Reflect.get(window, 'exported').push([id, dest]); };
  });
  await page.getByTestId('call-menu').click();
  await page.getByRole('menuitem', { name: /^(Export|Экспорт)$/ }).click();
  await expect(page.getByText(/Call file saved|Файл созвона сохранён/)).toBeVisible();
  const [[id, dest]] = await page.evaluate(() => Reflect.get(window, 'exported'));
  expect(id).toBe(CALL);
  expect(dest).toMatch(/\.md$/);
});
