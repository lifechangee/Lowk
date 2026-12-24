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

const instruction = (page: Page) => page.getByLabel('Task text', { exact: true });
const row = (page: Page, id: string) => page.locator(`[data-tpl=${id}] .main`);

test('a new style left for another row stays listed and reachable', async ({ page }) => {
  await open(page, '#/settings/templates');
  await page.getByRole('button', { name: 'New template' }).click();
  await instruction(page).fill('half typed');
  await row(page, 'brief').click();
  const kept = page.locator('[data-tpl=new]');
  await expect(kept).toContainText('Unsaved');
  await kept.locator('.main').click();
  await expect(instruction(page)).toHaveValue('half typed');
});

test('a style draft survives collapsing, switching rows and leaving the page', async ({ page }) => {
  await open(page, '#/settings/templates');
  await row(page, 'brief').click();
  await instruction(page).fill('first edit');
  await row(page, 'brief').click();
  await expect(page.locator('[data-tpl=brief] .nm')).toContainText('Unsaved');
  await row(page, 'brief').click();
  await expect(instruction(page)).toHaveValue('first edit');
  await row(page, 'complement').click();
  await row(page, 'brief').click();
  await expect(instruction(page)).toHaveValue('first edit');
  await instruction(page).fill('second edit');
  await page.evaluate(() => (location.hash = '#/settings/general'));
  await expect(page.locator('[data-testid=tpl-list]')).toHaveCount(0);
  await page.evaluate(() => (location.hash = '#/settings/templates'));
  await expect(page.locator('[data-tpl=brief] .nm')).toContainText('Unsaved');
  await row(page, 'brief').click();
  await expect(instruction(page)).toHaveValue('second edit');
});

test('the guide summary names the model in words', async ({ page }) => {
  await open(page, '#/onboarding/8', '&ack');
  await expect(page.locator('.sum')).toContainText('DeepSeek V4.1 Flash');
  await expect(page.locator('.sum')).not.toContainText('deepseek/');
});
