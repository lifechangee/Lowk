import { expect, test, type Page } from '@playwright/test';

test.use({ viewport: { width: 1280, height: 800 }, locale: 'en-US' });

const open = async (page: Page) => {
  await page.goto('/main.html?lang=en#/settings/providers');
  await expect(page.getByRole('heading', { name: 'LLM (answers)' })).toBeVisible();
  await expect(page.getByRole('textbox', { name: 'Model', exact: true })).not.toHaveValue('');
};

test('a typed model is saved on leaving the field and a draft survives another setting', async ({ page }) => {
  await open(page);
  const local = page.getByRole('textbox', { name: 'Local model name', exact: true });
  const model = page.getByRole('textbox', { name: 'Model', exact: true });
  await model.fill('vendor/typed');
  await page.getByRole('heading', { name: 'LLM (answers)' }).click();
  await local.fill('half typed');
  await page.getByRole('switch', { name: 'Model reasoning' }).evaluate((el: HTMLElement) => el.click());
  await expect(local).toHaveValue('half typed');
  await page.goto('/main.html?lang=en#/settings/general');
  await page.goto('/main.html?lang=en#/settings/providers');
  await expect(model).toHaveValue('vendor/typed');
});

test('a cleared model field takes the saved name back instead of saving nothing', async ({ page }) => {
  await open(page);
  const heading = page.getByRole('heading', { name: 'LLM (answers)' });
  for (const name of ['Model', 'Model for summaries']) {
    const field = page.getByRole('textbox', { name, exact: true });
    await expect(field).not.toHaveValue('');
    const saved = await field.inputValue();
    await field.fill('  ');
    await heading.click();
    await expect(field).toHaveValue(saved);
  }
});
