import { expect, test, type Page } from '@playwright/test';

const ACME = '01JC8Z3K6Q9X2M4N7R5T0V0001';

const T = {
  en: { newFolder: 'New folder', reason: 'A speech model on this computer is needed', link: 'Choose and download it in Settings', hint: 'sound, call text and questions to the AI do not go to a cloud' },
  ru: { newFolder: 'Новая папка', reason: 'Нужна модель распознавания на этом компьютере', link: 'Выбрать и скачать в настройках', hint: 'звук, текст созвонов и вопросы к ИИ не уходят в облако' },
} as const;

const row = (page: Page) => page.getByTestId('folder-local-only');
const box = (page: Page) => row(page).locator('input');
const need = (page: Page) => page.getByTestId('local-model-needed');
const install = (page: Page) => page.evaluate(async () => {
  const path = '/src/main/api/index.ts';
  await (await import(path)).api.engineInstall('voxtral-mini');
});

for (const lang of ['en', 'ru'] as const) {
  const t = T[lang];

  test.describe(`local only needs a local model ${lang}`, () => {
    test('with a model the switch works, even with cloud speech chosen', async ({ page }) => {
      await page.goto(`/main.html?lang=${lang}&stt=cloud#/folder/${ACME}`);
      await expect(box(page)).toBeEnabled();
      await expect(need(page)).toHaveCount(0);
      await expect(page.locator('.note', { hasText: t.hint })).toBeVisible();
      await box(page).check();
      await expect(box(page)).toBeChecked();
    });

    test('without a model it is greyed with a reason, and frees itself once one is installed', async ({ page }) => {
      await page.goto(`/main.html?lang=${lang}&localModel=none#/folder/${ACME}`);
      await expect(box(page)).toBeDisabled();
      await expect(need(page)).toContainText(t.reason);
      await expect(box(page)).toHaveAccessibleDescription(new RegExp(t.reason));
      await install(page);
      await expect(box(page)).toBeEnabled();
      await expect(need(page)).toHaveCount(0);
    });

    test('a new folder cannot be made local only without a model, and the link leads to Settings', async ({ page }) => {
      await page.goto(`/main.html?lang=${lang}&localModel=none#/`);
      await page.getByRole('button', { name: t.newFolder }).first().click();
      const create = page.getByTestId('new-folder-local-only').locator('input');
      await expect(create).toBeDisabled();
      await expect(create).toHaveAccessibleDescription(new RegExp(t.reason));
      await page.getByRole('dialog').getByRole('link', { name: t.link }).click();
      await expect(page).toHaveURL(/#\/settings\/providers$/);
      await expect(page.getByRole('dialog')).toHaveCount(0);
    });

    test('a local only folder without a model can be switched off, then stays off', async ({ page }) => {
      await page.goto(`/main.html?lang=${lang}&localModel=none&readable=localonly#/folder/${ACME}`);
      await expect(box(page)).toBeChecked();
      await expect(need(page)).toContainText(t.reason);
      await expect(box(page)).toBeEnabled();
      await box(page).uncheck();
      await expect(box(page)).not.toBeChecked();
      await expect(box(page)).toBeDisabled();
    });
  });
}

for (const [name, answer] of [['is not known yet', 'new Promise(() => {})'], ['failed', "Promise.reject(new Error('no'))"]] as const) {
  test(`the switch is not blocked while the model state ${name}`, async ({ page }) => {
    await page.goto('/main.html?lang=en&localModel=none#/');
    await expect(page.locator('.tb')).toBeVisible();
    await page.evaluate(async (body) => {
      const path = '/src/main/api/index.ts';
      (await import(path)).api.engineStatus = new Function(`return ${body}`) as never;
      location.hash = '#/folder/01JC8Z3K6Q9X2M4N7R5T0V0001';
    }, answer);
    await expect(box(page)).toBeEnabled();
    await expect(need(page)).toHaveCount(0);
  });
}

for (const [lang, colorScheme] of [['ru', 'dark'], ['en', 'light']] as const) {
  test(`pictures of the folder settings ${lang} ${colorScheme}`, async ({ page }, info) => {
    await page.emulateMedia({ colorScheme });
    for (const [name, query] of [['usable', ''], ['greyed', '&localModel=none'], ['on-without-model', '&localModel=none&readable=localonly']] as const) {
      await page.goto('about:blank');
      await page.goto(`/main.html?lang=${lang}${query}#/folder/${ACME}`);
      await expect(box(page)).toBeVisible();
      await expect(need(page)).toHaveCount(query ? 1 : 0);
      await page.screenshot({ path: `e2e/out/local-only/${info.project.name}-${lang}-${colorScheme}-${name}.png` });
    }
  });
}
