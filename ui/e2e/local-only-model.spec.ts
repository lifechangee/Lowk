import { expect, test, type Page } from '@playwright/test';

const ACME = '01JC8Z3K6Q9X2M4N7R5T0V0001';

const cloudSpeech = (page: Page) => page.evaluate(async () => {
  const path = '/src/main/state.svelte.ts';
  await (await import(path)).prefs.patch({ stt: { engine: 'soniox', cloud_vendor: 'soniox' } });
});
const speech = (page: Page) => page.evaluate(async () => {
  const path = '/src/main/state.svelte.ts';
  return (await import(path)).prefs.value.stt.engine;
});

const T = {
  en: { newFolder: 'New folder', speech: 'Speech recognition', card: 'for “Local only” folders', downloading: 'The speech model for this computer is downloading', progress: 'Show in settings', runtime: 'the speech component (lowk-stt-worker) is missing', download: /Download \(/, reason: 'A speech model on this computer is needed', link: 'Choose and download it in Settings', hint: 'sound, call text and questions to the AI do not go to a cloud' },
  ru: { newFolder: 'Новая папка', speech: 'Распознавание речи', card: 'для папок «Только локально»', downloading: 'Модель распознавания для этого компьютера скачивается', progress: 'Показать в настройках', runtime: 'не найден компонент распознавания (lowk-stt-worker)', download: /Скачать \(/, reason: 'Нужна модель распознавания на этом компьютере', link: 'Выбрать и скачать в настройках', hint: 'звук, текст созвонов и вопросы к ИИ не уходят в облако' },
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
      await page.goto(`/main.html?lang=${lang}#/`);
      await expect(page.locator('.tb')).toBeVisible();
      await cloudSpeech(page);
      await page.evaluate((f) => { location.hash = `#/folder/${f}`; }, ACME);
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
      await expect(page).toHaveURL(/#\/settings\/providers\/speech$/);
      await expect(page.getByRole('dialog')).toHaveCount(0);
    });

    test('with cloud speech the model is downloaded from the folder link and the engine stays', async ({ page }) => {
      await page.goto(`/main.html?lang=${lang}&localModel=none#/`);
      await expect(page.locator('.tb')).toBeVisible();
      await cloudSpeech(page);
      await page.evaluate((f) => { location.hash = `#/folder/${f}`; }, ACME);
      await expect(box(page)).toBeDisabled();
      await need(page).getByRole('link', { name: t.link }).click();
      await expect(page.getByRole('heading', { name: t.speech })).toBeInViewport();
      const card = page.getByTestId('engine-card');
      await expect(card).toContainText(t.card);
      await card.getByRole('button', { name: t.download }).click();
      await expect(card.getByTestId('model-chip')).toHaveAttribute('data-state', 'ready', { timeout: 8000 });
      expect(await speech(page)).toBe('soniox');
      await page.evaluate((f) => { location.hash = `#/folder/${f}`; }, ACME);
      await expect(box(page)).toBeEnabled();
      await expect(need(page)).toHaveCount(0);
    });

    test('during a cloud call in the folder, without a model the switch stays greyed with the reason', async ({ page }) => {
      await page.goto(`/main.html?lang=${lang}&stt=cloud&localModel=none#/`);
      await expect(page.locator('.tb')).toBeVisible();
      await cloudSpeech(page);
      await page.evaluate(async () => {
        const path = '/src/main/api/index.ts';
        const { api } = await import(path);
        const real = api.engineStatus.bind(api);
        api.engineStatus = async () => {
          const status = await real();
          (window as Window & { __statusRead?: boolean }).__statusRead = true;
          return status;
        };
      });
      const cloudFolder = await page.evaluate(async (folder) => {
        const [state, api] = ['/src/main/state.svelte.ts', '/src/main/api/index.ts'];
        await (await import(state)).session.start(folder, null, 'x');
        return (await (await import(api)).api.sessionState()).cloud_folder;
      }, ACME);
      expect(cloudFolder).toEqual({ kind: 'user', id: ACME });
      await page.evaluate((f) => { location.hash = `#/folder/${f}`; }, ACME);
      await page.waitForFunction(() => (window as Window & { __statusRead?: boolean }).__statusRead);
      await expect(need(page)).toContainText(t.reason);
      await expect(need(page).getByRole('link', { name: t.link })).toBeVisible();
      expect(await page.evaluate(async () => {
        const path = '/src/main/state.svelte.ts';
        return (await import(path)).session.phase;
      })).toBe('recording');
      await box(page).click({ force: true });
      await expect(page.getByRole('dialog')).toHaveCount(0);
      await expect(box(page)).not.toBeChecked();
      await expect(box(page)).toBeDisabled();
    });

    test('an installed model that cannot run does not count', async ({ page }) => {
      await page.goto(`/main.html?lang=${lang}&runtime=missing#/folder/${ACME}`);
      await expect(box(page)).toBeDisabled();
      await expect(need(page)).toContainText(t.runtime);
      await expect(need(page).getByRole('link', { name: t.progress })).toBeVisible();
      await expect(need(page).getByRole('link', { name: t.link })).toHaveCount(0);
    });

    test('a page opened in the middle of a download says so', async ({ page }) => {
      await page.goto(`/main.html?lang=${lang}&localModel=none&needed=downloading#/folder/${ACME}`);
      await expect(box(page)).toBeDisabled();
      await expect(need(page)).toContainText(t.downloading);
      await expect(need(page)).toContainText(t.progress);
      await expect(need(page)).not.toContainText(t.link);
    });

    test('the reason follows a download and returns to normal when it is cancelled', async ({ page }) => {
      await page.goto(`/main.html?lang=${lang}&localModel=none&install=slow#/folder/${ACME}`);
      await expect(need(page)).toContainText(t.reason);
      await page.evaluate(async () => {
        const path = '/src/main/api/index.ts';
        void (await import(path)).api.engineInstall('voxtral-mini').catch(() => undefined);
      });
      await expect(need(page)).toContainText(t.downloading);
      await page.evaluate(async () => {
        const path = '/src/main/api/index.ts';
        await (await import(path)).api.engineInstallCancel();
      });
      await expect(need(page)).toContainText(t.reason);
      await expect(need(page).getByRole('link', { name: t.link })).toBeVisible();
      await expect(box(page)).toBeDisabled();
    });

    test('switching off by keyboard moves the focus to the link, and only then', async ({ page }) => {
      const open = async () => {
        await page.goto('about:blank');
        await page.goto(`/main.html?lang=${lang}&localModel=none&readable=localonly#/folder/${ACME}`);
        await expect(need(page)).toBeVisible();
      };
      await open();
      await box(page).focus();
      await page.keyboard.press('Space');
      await expect(box(page)).toBeDisabled();
      await expect(need(page).getByRole('link')).toBeFocused();

      await open();
      await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
      await box(page).evaluate((e: HTMLInputElement) => e.click());
      await expect(box(page)).toBeDisabled();
      await expect(page.locator('body')).toBeFocused();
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

for (const [lang, theme] of [['ru', 'dark'], ['en', 'light']] as const) {
  test(`pictures ${lang} ${theme}`, async ({ page }, info) => {
    const open = async (query: string) => {
      await page.goto('about:blank');
      await page.goto(`/main.html?lang=${lang}${query}#/`);
      await expect(page.locator('.tb')).toBeVisible();
      if (theme === 'light') await page.evaluate(() => (document.documentElement.dataset.theme = 'light'));
    };
    const go = (hash: string) => page.evaluate((h) => { location.hash = h; }, hash);
    const shot = (name: string) => page.screenshot({ path: `e2e/out/local-only/${info.project.name}-${lang}-${theme}-${name}.png` });
    for (const [name, query] of [['usable', ''], ['greyed', '&localModel=none'], ['on-without-model', '&localModel=none&readable=localonly']] as const) {
      await open(query);
      await go(`#/folder/${ACME}`);
      await expect(box(page)).toBeVisible();
      await expect(need(page)).toHaveCount(query ? 1 : 0);
      await shot(name);
    }
    await page.setViewportSize({ width: 800, height: 520 });
    await open('&localModel=none');
    await go(`#/folder/${ACME}`);
    await expect(need(page)).toBeVisible();
    await shot('greyed-narrowest');
    await page.setViewportSize({ width: 1280, height: 720 });
    await open('&localModel=none');
    await cloudSpeech(page);
    await go('#/settings/providers/speech');
    const card = page.getByTestId('engine-card');
    const download = card.getByRole('button', { name: T[lang].download });
    await expect(download).toBeVisible();
    await expect(card).toBeInViewport({ ratio: 1 });
    await shot('settings-cloud-not-installed');
    await download.click();
    await expect(card.getByTestId('model-chip')).toHaveAttribute('data-state', 'ready', { timeout: 8000 });
    await card.scrollIntoViewIfNeeded();
    await shot('settings-cloud-installed');
  });
}
