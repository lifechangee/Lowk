import { mkdirSync } from 'node:fs';
import { expect, test, type Page } from '@playwright/test';

test.use({ viewport: { width: 360, height: 320 }, deviceScaleFactor: 2 });

const OUT = 'e2e/out/stuck';

type Call = { cmd: string; args: unknown };

const mock = (first: unknown) => {
  const cbs: Record<number, (e: unknown) => void> = {};
  const handlers: Record<string, number[]> = {};
  const calls: Call[] = [];
  let n = 1;
  Object.assign(window, {
    __calls: calls,
    __fire: (event: string, payload: unknown) => (handlers[event] ?? []).forEach((id) => cbs[id]!({ event, id, payload })),
    __TAURI_INTERNALS__: {
      transformCallback: (cb: (e: unknown) => void) => ((cbs[n] = cb), n++),
      unregisterCallback: (id: number) => delete cbs[id],
      invoke: async (cmd: string, args: { event: string; handler: number }) => {
        if (cmd === 'plugin:event|listen') (handlers[args.event] ??= []).push(args.handler);
        else if (cmd === 'stuck_screen') return first;
        else calls.push({ cmd, args });
        return null;
      },
    },
  });
};

const title = { ru: 'План запуска', en: 'Launch plan' };
const call = { ru: 'Созвон с командой', en: 'Team sync' };

const WINDOWS = (l: 'ru' | 'en') => [
  ['1', { kind: 'stuck', lost_lines: false }, [160, 140]],
  ['1b', { kind: 'stuck', lost_lines: true }, [140, 140]],
  ['2', { kind: 'unsaved', title: title[l], lost_lines: false }, [160, 140]],
  ['1b+2', { kind: 'unsaved', title: title[l], lost_lines: true }, [140, 140]],
  ['2a', { kind: 'saving', title: title[l], lost_lines: false }, [160, 140]],
  ['2b', { kind: 'save_failed', title: title[l] }, [140, 120]],
  ['3', { kind: 'restarting' }, [76, 76]],
  ['4', { kind: 'recovered', title: call[l], duration_s: 47 * 60, partly: false }, [120, 120]],
  ['4b', { kind: 'recovered', title: call[l], duration_s: 47 * 60, partly: true }, [120, 120]],
  ['5', { kind: 'failed' }, [120, 120]],
] as const;

const TEXT = {
  ru: {
    '1': ['Прошлый звонок завис при сохранении', 'Чтобы начать новый, перезапустите Lowk. Расшифровка на диске, может пропасть последняя фраза.', 'Перезапустить', 'Позже'],
    '1b': ['Прошлый звонок завис при сохранении', 'Чтобы начать новый, перезапустите Lowk.\nЧасть расшифровки не записалась и пропадёт.', 'Перезапустить', 'Позже'],
    '2': ['Прошлый звонок завис при сохранении', 'Расшифровка на диске, может пропасть последняя фраза. Правка в документе План запуска не сохранена.', 'Сохранить правку и перезапустить', 'Позже'],
    '1b+2': ['Прошлый звонок завис при сохранении', 'Часть расшифровки не записалась и пропадёт.\nПравка в документе План запуска не сохранена.', 'Сохранить правку и перезапустить', 'Позже'],
    '2a': ['Прошлый звонок завис при сохранении', 'Расшифровка на диске, может пропасть последняя фраза. Правка в документе План запуска не сохранена.', 'Сохраняю правку…', 'Позже'],
    '2b': ['Правку сохранить не удалось', 'Скопируйте её из документа План запуска, иначе при перезапуске она пропадёт.', 'Открыть документ', 'Перезапустить без правки'],
    '3': ['Lowk перезапускается', 'После запуска звонок восстановится сам'],
    '4': ['Звонок восстановлен', 'Созвон с командой, 47 мин', 'Открыть', 'Закрыть'],
    '4b': ['Звонок восстановлен не полностью', 'Созвон с командой, 47 мин', 'Открыть', 'Закрыть'],
    '5': ['Звонок не восстановился', 'Расшифровка осталась в файле на диске', 'Показать файл', 'Закрыть'],
  },
  en: {
    '1': ['The last call got stuck while saving', 'Restart Lowk to start a new one. The transcript is on disk, the last phrase may be lost.', 'Restart', 'Later'],
    '1b': ['The last call got stuck while saving', 'Restart Lowk to start a new one.\nPart of the transcript was not saved and will be lost.', 'Restart', 'Later'],
    '2': ['The last call got stuck while saving', 'The transcript is on disk, the last phrase may be lost. Your edit in Launch plan is not saved.', 'Save edit and restart', 'Later'],
    '1b+2': ['The last call got stuck while saving', 'Part of the transcript was not saved and will be lost.\nYour edit in Launch plan is not saved.', 'Save edit and restart', 'Later'],
    '2a': ['The last call got stuck while saving', 'The transcript is on disk, the last phrase may be lost. Your edit in Launch plan is not saved.', 'Saving the edit…', 'Later'],
    '2b': ['The edit could not be saved', 'Copy it from Launch plan, or it will be lost on restart.', 'Open document', 'Restart without the edit'],
    '3': ['Lowk is restarting', 'The call will be recovered after the start'],
    '4': ['Call recovered', 'Team sync, 47 min', 'Open', 'Close'],
    '4b': ['Call partly recovered', 'Team sync, 47 min', 'Open', 'Close'],
    '5': ['The call could not be recovered', 'The transcript is still in a file on disk', 'Show file', 'Close'],
  },
} as const;

async function open(page: Page, view: unknown, ru = true, light = false) {
  await page.addInitScript(mock, { view, ru, light });
  await page.goto('/stuck.html');
  await page.waitForSelector('[role=dialog]');
}
const fire = (page: Page, view: unknown, ru = true, light = false) => page.evaluate((s) => Reflect.get(window, '__fire')('stuck://screen', s), { view, ru, light });
const calls = (page: Page): Promise<Call[]> => page.evaluate(() => Reflect.get(window, '__calls'));
const card = (page: Page) => page.getByRole('dialog');
const later = (page: Page) => card(page).locator('button').nth(1).boundingBox();

for (const lang of ['ru', 'en'] as const) {
  for (const theme of ['dark', 'light'] as const) {
    test(`every window, ${lang} ${theme}`, async ({ page, browser }, info) => {
      mkdirSync(OUT, { recursive: true });
      const ru = lang === 'ru';
      const shots: { id: string; png: string }[] = [];
      await open(page, { kind: 'restarting' }, ru, theme === 'light');
      await page.evaluate((c) => (document.body.style.background = c), theme === 'dark' ? '#2a2a2f' : '#e4e4e8');
      for (const [id, view] of WINDOWS(lang)) {
        await fire(page, view, ru, theme === 'light');
        await expect(card(page).locator('.t')).toHaveText(TEXT[lang][id][0]);
        const [, body, ...buttons] = TEXT[lang][id];
        expect((await card(page).locator('p').textContent())!.trim()).toBe(body.replace('\n', ''));
        await expect(card(page).locator('br')).toHaveCount(body.split('\n').length - 1);
        const labels = await card(page).locator('button').allInnerTexts();
        expect(labels.map((s) => s.trim())).toEqual(buttons);
        const box = (await card(page).boundingBox())!;
        expect(box.width).toBe(360);
        const [head, text, row] = await card(page).evaluate((c) => ['.t', 'p', '.b'].map((s) => c.querySelector(s)?.getBoundingClientRect().height ?? 0));
        expect([head, text! % 20, row]).toEqual([20, 0, buttons.length ? 28 : 0]);
        expect(box.height).toBe(2 + 16 + head! + 4 + text! + (row ? 16 + row : 0) + 16);
        await expect.poll(async () => (await calls(page)).at(-1)).toEqual({ cmd: 'stuck_fit', args: { height: box.height } });
        const png = await card(page).screenshot({ path: `${OUT}/${info.project.name}-${lang}-${theme}-${id}.png` });
        shots.push({ id, png: png.toString('base64') });
      }
      const sheet = await browser.newPage({ viewport: { width: 824, height: 400 }, deviceScaleFactor: 2 });
      const bg = theme === 'dark' ? '#2a2a2f;color:#ececf0' : '#e4e4e8;color:#1c1c20';
      await sheet.setContent(
        `<body style="margin:0;padding:32px;background:${bg};font:13px/20px -apple-system,sans-serif;display:grid;grid-template-columns:360px 360px;gap:32px 40px;align-items:start">${shots.map((s) => `<section><div style="margin-bottom:8px">${s.id}</div><img width="360" src="data:image/png;base64,${s.png}"></section>`).join('')}`,
      );
      await sheet.evaluate(() => Promise.all([...document.images].map((i) => i.decode())));
      await sheet.screenshot({ path: `${OUT}/${info.project.name}-sheet-${lang}-${theme}.png`, fullPage: true });
      await sheet.close();
    });
  }

  test(`window heights as in the sketch, ${lang} @machine-specific`, async ({ page }) => {
    const ru = lang === 'ru';
    await open(page, { kind: 'restarting' }, ru);
    for (const [id, view, height] of WINDOWS(lang)) {
      await fire(page, view, ru);
      await expect(card(page).locator('.t')).toHaveText(TEXT[lang][id][0]);
      expect((await card(page).boundingBox())!.height, id).toBe(height[ru ? 0 : 1] + 2);
    }
  });

  test(`saving keeps the width of the first button, ${lang}`, async ({ page }) => {
    const view = { kind: 'unsaved', title: title[lang], lost_lines: false };
    await open(page, view, lang === 'ru');
    const before = await later(page);
    await fire(page, { ...view, kind: 'saving' }, lang === 'ru');
    await expect(card(page).locator('button').first()).toBeDisabled();
    expect(await later(page)).toEqual(before);
  });
}

test('each button says which one was pressed; Enter and Esc press nothing', async ({ page }) => {
  await open(page, { kind: 'stuck', lost_lines: false });
  const pressed = async () => (await calls(page)).filter((c) => c.cmd === 'stuck_press').map((c) => c.args.button);
  await page.keyboard.press('Tab');
  await page.keyboard.press('Enter');
  await page.keyboard.press('Escape');
  expect(await pressed()).toEqual([]);
  const want: string[] = [];
  for (const [view, ids] of [
    [{ kind: 'stuck', lost_lines: false }, ['restart', 'later']],
    [{ kind: 'unsaved', title: 'x', lost_lines: false }, ['restart', 'later']],
    [{ kind: 'save_failed', title: 'x' }, ['open_document', 'discard_edit']],
    [{ kind: 'recovered', title: 'x', duration_s: 60, partly: false }, ['open', 'close']],
    [{ kind: 'failed' }, ['show_file', 'close']],
  ] as const) {
    await fire(page, view);
    for (const [i, id] of ids.entries()) {
      await card(page).locator('button').nth(i).click();
      want.push(id);
    }
  }
  expect(await pressed()).toEqual(want);
});

test('long titles stay on one line and lengths read well', async ({ page }) => {
  const long = 'Квартальное планирование продуктовой команды и подрядчиков на следующий год';
  const oneWord = 'x'.repeat(200);
  await open(page, { kind: 'recovered', title: long, duration_s: 40, partly: false });
  mkdirSync(OUT, { recursive: true });
  const line = card(page).locator('p');
  const fits = () => card(page).evaluate((c) => c.scrollWidth <= c.clientWidth);
  expect((await line.boundingBox())!.height).toBe(20);
  await expect(line.locator('span')).toHaveText(', 40 сек');
  expect(await fits()).toBe(true);
  await card(page).screenshot({ path: `${OUT}/long-4.png` });
  for (const [s, ru, text] of [[3600, true, ', 1 ч'], [3900, true, ', 1 ч 05 мин'], [3900, false, ', 1 h 05 min']] as const) {
    await fire(page, { kind: 'recovered', title: oneWord, duration_s: s, partly: false }, ru);
    await expect(line.locator('span')).toHaveText(text);
    expect((await line.boundingBox())!.height).toBe(20);
    expect(await fits()).toBe(true);
  }
  await fire(page, { kind: 'recovered', title: '  ', duration_s: 60, partly: false });
  await expect(line.locator('b')).toHaveText('Без названия');
  await fire(page, { kind: 'unsaved', title: long, lost_lines: false });
  expect(await fits()).toBe(true);
  expect((await line.locator('b').boundingBox())!.height).toBe(20);
  await card(page).screenshot({ path: `${OUT}/long-2.png` });
});

for (const lang of ['ru', 'en'] as const) {
  for (const theme of ['dark', 'light'] as const) {
    test(`main window: one line and Restart in place of Saving, ${lang} ${theme}`, async ({ page }, info) => {
      const [line, button] = lang === 'ru' ? ['Прошлый звонок завис при сохранении', 'Перезапустить'] : ['The last call got stuck while saving', 'Restart'];
      await page.setViewportSize({ width: 1000, height: 700 });
      await page.goto(`/main.html?lang=${lang}&stuck=01JC8Z3K6Q9X2M4N7R5T0V0101#/`);
      if (theme === 'light') await page.evaluate(() => (document.documentElement.dataset.theme = 'light'));
      const pill = page.locator('.recpill');
      await expect(pill.locator('.stuck')).toHaveText(line);
      await expect(pill.locator('.t')).toHaveCount(0);
      await pill.getByRole('button', { name: lang === 'ru' ? 'Открыть' : 'Open' }).click();
      const bar = page.locator('.livebar');
      await expect(bar.locator('.m')).toHaveText(line);
      await expect(bar.locator('.t')).toHaveCount(0);
      await expect(bar.getByRole('button')).toHaveText([button]);
      expect((await bar.locator('.m').boundingBox())!.height).toBe(20);
      const [open, restart] = await pill.getByRole('button').evaluateAll((all) => all.map((e) => e.getBoundingClientRect().top));
      expect(open).toBe(restart);
      expect(await pill.evaluate((e) => [e, ...e.querySelectorAll<HTMLElement>('.stuck, button')].filter((x) => x.scrollWidth > x.clientWidth + 1 || x.scrollHeight > x.clientHeight + 1).length)).toBe(0);
      await page.screenshot({ path: `${OUT}/${info.project.name}-main-${lang}-${theme}.png` });
      await bar.getByRole('button', { name: button }).click();
      expect(await page.evaluate(() => Reflect.get(window, '__lowkStuckRestart'))).toBe(1);
    });
  }
}

test('a failed recovery the small window could not show is told by the main window', async ({ page }) => {
  await page.clock.install();
  await page.goto('/main.html?lang=en&outcome=failed#/');
  const notice = page.locator('.toast');
  await expect(notice).toContainText('The call could not be recovered.');
  await expect(notice.getByRole('button', { name: 'Show file' })).toBeVisible();
  await page.clock.fastForward('01:00:00');
  await expect(notice).toBeVisible();
  await notice.getByRole('button', { name: 'Close' }).click();
  await expect(notice).toHaveCount(0);
});

for (const [mode, ok] of [['fail', false], ['slow', true]] as const) {
  test(`a document save that ${mode === 'fail' ? 'fails' : 'takes over five seconds'} is answered ok: ${ok}`, async ({ page }) => {
    await page.goto(`/main.html?lang=en&docsave=${mode}#/doc/01JC8Z3K6Q9X2M4N7R5T0V0401`);
    await page.getByRole('button', { name: 'Edit' }).click();
    await page.locator('.cm-content, textarea.fb').first().click();
    await page.keyboard.type('edit');
    await page.evaluate(() => void Reflect.get(window, '__lowkStuckSave')(3));
    const answer = () => page.evaluate(() => Reflect.get(window, '__lowkStuckSaved'));
    if (mode === 'slow') {
      await page.waitForTimeout(5200);
      expect(await answer()).toBeUndefined();
    }
    await expect.poll(answer).toEqual({ ticket: 3, ok });
    const still = () => page.evaluate(() => Reflect.get(window, '__lowkStuckEdit'));
    if (ok) await expect.poll(still).toBeNull();
    else expect(await still()).toBeTruthy();
  });
}

test('an unsaved document edit is reported and saved on request', async ({ page }) => {
  await page.goto('/main.html?lang=en#/doc/01JC8Z3K6Q9X2M4N7R5T0V0401');
  await page.getByRole('button', { name: 'Edit' }).click();
  const reported = () => page.evaluate(() => Reflect.get(window, '__lowkStuckEdit'));
  await page.locator('.cm-content, textarea.fb').first().click();
  await page.keyboard.type('правка');
  await expect.poll(reported).toBeTruthy();
  await page.evaluate(() => Reflect.get(window, '__lowkStuckSave')(7));
  await expect.poll(() => page.evaluate(() => Reflect.get(window, '__lowkStuckSaved'))).toEqual({ ticket: 7, ok: true });
  await expect.poll(reported).toBeNull();
});

for (const theme of ['dark', 'light'] as const) {
  test(`Home while stuck draws no live call, ru ${theme}`, async ({ page }, info) => {
    await page.setViewportSize({ width: 1000, height: 700 });
    await page.goto('/main.html?lang=ru&stuck=01JC8Z3K6Q9X2M4N7R5T0V0101#/');
    if (theme === 'light') await page.evaluate(() => (document.documentElement.dataset.theme = 'light'));
    const row = page.locator('.tr.livec');
    await expect(row).toContainText('Прошлый звонок завис при сохранении');
    await expect(row).not.toContainText(/\d:\d\d|идёт запись|Запись/);
    await expect(row.locator('.sdot')).toBeVisible();
    expect(await row.locator('small').evaluate((e) => e.scrollWidth - e.clientWidth)).toBeLessThanOrEqual(0);
    await expect(page.locator('.rdot')).toHaveCount(0);
    await expect(page.locator('body')).not.toContainText(/\d\d:\d\d:\d\d/);
    await page.screenshot({ path: `${OUT}/${info.project.name}-home-ru-${theme}.png` });
  });
}

test('nothing calls a stuck Stop a recording: update notice, update card, paused re-transcription', async ({ page }) => {
  const line = 'The last call got stuck while saving';
  const stuck = 'stuck=01JC8Z3K6Q9X2M4N7R5T0V0102';
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto(`/main.html?lang=en&update=available&${stuck}#/`);
  const notice = page.getByTestId('update-notice');
  await notice.getByRole('button', { name: 'Update' }).click();
  await expect(notice).toHaveAttribute('data-phase', 'ready');
  await expect(notice).toContainText(line);
  await expect(notice.getByRole('button')).toHaveText(['Later']);
  await page.goto(`/main.html?lang=en&update=recording&${stuck}#/settings/general`);
  await page.getByRole('button', { name: 'Check now' }).click();
  await expect(page.getByTestId('update-note')).toHaveText(line);
  await page.goto(`/main.html?lang=en&retx=pause&${stuck}#/call/01JC8Z3K6Q9X2M4N7R5T0V0101`);
  await page.getByTestId('retx-bar').getByRole('button', { name: 'Re-transcribe recording' }).click();
  await expect(page.getByTestId('retx-state')).toHaveText(line);
});
