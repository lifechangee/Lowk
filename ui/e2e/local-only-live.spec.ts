import { expect, test, type Page } from '@playwright/test';

const ACME = '01JC8Z3K6Q9X2M4N7R5T0V0001';
const EMPTY = '01JC8Z3K6Q9X2M4N7R5T0V0005';

const T = {
  en: { title: 'Turn on “Local only”?', on: 'Turn on', cancel: 'Cancel', lost: 'will not be saved as text' },
  ru: { title: 'Включить «Только локально»?', on: 'Включить', cancel: 'Отмена', lost: 'не сохранится текстом' },
} as const;

const box = (page: Page) => page.getByTestId('folder-local-only').locator('input');
const ask = (page: Page) => page.getByRole('dialog');

async function open(page: Page, lang: keyof typeof T, stt: 'cloud' | 'local', callIn: string | null) {
  await page.goto(`/main.html?lang=${lang}&stt=${stt}#/`);
  await expect(page.locator('.tb')).toBeVisible();
  if (callIn) await page.evaluate(async (folder) => {
    const path = '/src/main/state.svelte.ts';
    await (await import(path)).session.start(folder, null, 'x');
  }, callIn);
  await go(page, ACME);
}

async function go(page: Page, folder: string) {
  await page.evaluate((f) => { location.hash = `#/folder/${f}`; }, folder);
  await expect(box(page)).toBeVisible();
}

async function reopen(page: Page) {
  await go(page, EMPTY);
  await go(page, ACME);
}

for (const lang of ['en', 'ru'] as const) {
  const t = T[lang];

  test.describe(`local only during a call ${lang}`, () => {
    test('asks first, and cancel leaves the switch off', async ({ page }) => {
      await open(page, lang, 'cloud', ACME);
      await box(page).click();
      await expect(page.getByRole('dialog', { name: t.title })).toContainText(t.lost);
      await expect(box(page)).not.toBeChecked();
      await ask(page).getByRole('button', { name: t.cancel }).click();
      await expect(page.getByRole('dialog')).toHaveCount(0);
      await reopen(page);
      await expect(box(page)).not.toBeChecked();
    });

    test('turn on switches the folder and the lasting message appears', async ({ page }) => {
      await open(page, lang, 'cloud', ACME);
      await box(page).click();
      await ask(page).getByRole('button', { name: t.on }).click();
      await expect(page.getByRole('dialog')).toHaveCount(0);
      await expect(box(page)).toBeChecked();
      await page.evaluate(async () => {
        const [state, api] = ['/src/main/state.svelte.ts', '/src/main/api/index.ts'];
        (await import(state)).session.sync(await (await import(api)).api.sessionState());
      });
      await expect(page.getByTestId('cloud-cut')).toBeVisible();
      await page.evaluate(async () => {
        const path = '/src/main/state.svelte.ts';
        (await import(path)).session.phase = 'paused';
      });
      await expect(page.getByTestId('cloud-cut')).toBeVisible();
    });

    test('the overlay line fits the real window in one piece', async ({ page }, info) => {
      await page.setViewportSize({ width: 600, height: 384 });
      await page.goto(`/overlay.html?still=1&expose=1&bare=1&bg=dark&t=25&lang=${lang}`);
      await page.waitForSelector('.ans .body');
      await page.evaluate(() => {
        const s = (window as Window & { __ovStore?: { cloudCut: boolean; fontPx: number } }).__ovStore!;
        s.fontPx = 18;
        s.cloudCut = true;
      });
      const toast = page.getByTestId('cloud-cut').locator('.toast');
      await expect(toast).toBeVisible();
      await page.screenshot({ path: info.outputPath(`cloud-cut-${lang}.png`) });
      const cut = await toast.evaluate((e) =>
        [e, e.querySelector('.lbl')!].some((x) => x.scrollWidth > x.clientWidth + 1 || x.getBoundingClientRect().right > window.innerWidth - 8),
      );
      expect(cut).toBe(false);
    });

    test('the question stays answerable when the call ends under it', async ({ page }) => {
      await open(page, lang, 'cloud', ACME);
      await box(page).click();
      await expect(ask(page)).toBeVisible();
      await page.evaluate(async () => {
        const path = '/src/main/state.svelte.ts';
        await (await import(path)).session.stop();
      });
      await ask(page).getByRole('button', { name: t.on }).click();
      await go(page, ACME);
      await expect(box(page)).toBeChecked();
    });

    for (const [name, stt, callIn] of [
      ['without a call', 'cloud', null],
      ['for a call in another folder', 'cloud', EMPTY],
      ['for a call on a local engine', 'local', ACME],
    ] as const) {
      test(`does not ask ${name}, in either direction`, async ({ page }) => {
        await open(page, lang, stt, callIn);
        await box(page).click();
        await expect(box(page)).toBeChecked();
        await reopen(page);
        await expect(box(page)).toBeChecked();
        await box(page).click();
        await expect(box(page)).not.toBeChecked();
        await expect(page.getByRole('dialog')).toHaveCount(0);
      });
    }
  });
}
