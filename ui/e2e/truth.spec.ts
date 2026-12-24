import { expect, test, type Page } from '@playwright/test';

const CALL = '01JC8Z3K6Q9X2M4N7R5T0V0101';

const open = async (page: Page, hash: string, query = '') => {
  await page.goto(`/main.html?lang=en${query}${hash}`);
};

const refuse = (page: Page, method: string) =>
  page.evaluate(async (name) => {
    const path = '/src/main/api/index.ts';
    const { api, CommandError } = await import(path);
    api[name] = async () => { throw new CommandError({ code: 'io', params: {} }); };
  }, method);

const IO = 'Could not read or write a file';

test('a call that could not be moved to trash stays open and says why', async ({ page }) => {
  await open(page, `#/call/${CALL}`);
  await page.getByTestId('call-menu').click();
  await refuse(page, 'callTrash');
  await page.getByRole('menuitem', { name: 'Move to trash' }).click();
  await expect(page.getByText(IO)).toBeVisible();
  expect(await page.evaluate(() => location.hash)).toContain(CALL);
});
