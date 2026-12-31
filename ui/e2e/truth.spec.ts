import { expect, test, type Page } from '@playwright/test';

declare global {
  var sent: string[];
  var done: () => void;
  var progress: (event: { doc: string; status: string; error: null; done: number; total: number }) => void;
}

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

test('the core list decides which styles are built in and what reset restores', async ({ page }) => {
  await open(page, '#/settings/general');
  await page.evaluate(async () => {
    const path = '/src/main/api/index.ts';
    const { api } = await import(path);
    const all = (await api.settingsGet()).templates;
    api.templateDefaults = async () => all.map((t: { id: string }) => (t.id === 'objection' ? { ...t, instruction: 'From the core' } : t));
  });
  await page.evaluate(() => (location.hash = '#/settings/templates'));
  await row(page, 'objection').click();
  const editor = page.getByTestId('tpl-editor');
  await expect(page.getByTestId('tpl-builtin')).toBeVisible();
  await expect(editor.getByRole('button', { name: 'Delete' })).toHaveCount(0);
  await page.getByRole('button', { name: 'Reset to defaults' }).click();
  await page.locator('.modal').getByRole('button', { name: 'Reset' }).click();
  await expect(page.locator('[data-tpl=objection] .pv')).toHaveText('From the core');
});

const patchApi = (page: Page, body: string) =>
  page.evaluate(async (code) => {
    const path = '/src/main/api/index.ts';
    const { api } = await import(path);
    new Function('api', code)(api);
  }, body);

const settings = (page: Page) =>
  page.evaluate(async () => {
    const path = '/src/main/api/index.ts';
    const { api } = await import(path);
    return api.settingsGet();
  });

const go = (page: Page, hash: string) => page.evaluate((h) => (location.hash = h), hash);

const next = (page: Page) => page.locator('.nav').getByRole('button', { name: 'Continue', exact: true });

test('the guide starts from the saved source and Skip changes nothing', async ({ page }) => {
  await open(page, '#/onboarding/2');
  await expect(page.locator('.opt', { hasText: 'One app' })).toHaveAttribute('aria-checked', 'true');
  await expect(page.locator('.apps [data-source-value]')).toHaveAttribute('data-source-value', 'app:us.zoom.xos');
  await page.locator('.opt', { hasText: 'Whole system audio' }).click();
  await page.locator('.nav').getByRole('button', { name: 'Skip', exact: true }).click();
  await expect(page).toHaveURL(/onboarding\/3/);
  expect((await settings(page)).audio.default_source).toEqual({ kind: 'app', id: 'us.zoom.xos' });
});

test('the guide run again keeps an engine that was not touched', async ({ page }) => {
  await open(page, '#/');
  await page.evaluate(async () => {
    const path = '/src/main/state.svelte.ts';
    const { prefs } = await import(path);
    await prefs.patch({ stt: { engine: 'voxtral-mini' } });
  });
  await go(page, '#/onboarding/4');
  await expect(page.getByText('Nemotron, plus Whisper')).toBeVisible();
  await next(page).click();
  await expect(page).toHaveURL(/onboarding\/5/);
  expect((await settings(page)).stt.engine).toBe('voxtral-mini');
});

test('stop shows saving and takes no second press until the core answers', async ({ page }) => {
  await open(page, '#/');
  await page.locator('.side .nc button.btn.primary').click();
  await page.getByTestId('start-listen').click();
  await page.locator('.np button.btn.primary').click();
  await page.waitForSelector('.recpill');
  await patchApi(page, 'api.sessionStop = () => new Promise(() => {});');
  await page.locator('.recpill button.stop').click();
  await expect(page.locator('.recpill button.stop')).toBeDisabled();
  await expect(page.locator('.recpill button.stop')).toContainText('Saving');
});

test('a trash that could not be emptied says why', async ({ page }) => {
  await open(page, '#/folder/sys:unsorted');
  await page.locator('.tbl .tr').first().waitFor();
  await page.evaluate(async (id) => {
    const path = '/src/main/state.svelte.ts';
    const { library } = await import(path);
    await library.trashCall(id);
  }, CALL);
  await go(page, '#/folder/sys:trash');
  await page.getByRole('button', { name: 'Empty trash' }).click();
  await refuse(page, 'trashEmpty');
  await page.locator('.modal').getByRole('button', { name: 'Empty trash' }).click();
  await expect(page.getByText(IO)).toBeVisible();
});

test('a key that could not be removed says why', async ({ page }) => {
  await open(page, '#/');
  await patchApi(page, 'api.secretStatus = async () => true;');
  await refuse(page, 'secretDelete');
  await go(page, '#/settings/providers');
  await page.getByRole('button', { name: 'Remove key' }).first().click();
  await expect(page.getByText(IO)).toBeVisible();
});

test('a vault that could not be moved is not reported as changed', async ({ page }) => {
  await open(page, '#/settings/storage');
  await patchApi(page, "api.pickVaultDir = async () => '/tmp/other';");
  await refuse(page, 'settingsPatch');
  await page.getByRole('button', { name: 'Change' }).first().click();
  await expect(page.getByTestId('settings-unsaved')).toBeVisible();
  await expect(page.getByText('Storage location changed')).toHaveCount(0);
});

test('instructions typed while a save runs are sent afterwards', async ({ page }) => {
  await open(page, '#/folder/01JC8Z3K6Q9X2M4N7R5T0V0001/instructions');
  const box = page.getByTestId('instructions-tab').locator('textarea');
  await expect(box).toBeEnabled();
  await patchApi(page, `globalThis.sent = []; api.folderUpdate = (id, p) => new Promise((done) => { globalThis.sent.push(p.instructions); globalThis.done = done; });`);
  await box.fill('first');
  await page.waitForFunction(() => globalThis.sent.length === 1);
  await box.fill('first and more');
  await page.evaluate(() => globalThis.done());
  await page.waitForFunction(() => globalThis.sent.includes('first and more'), undefined, { timeout: 5000 });
});

test('text typed while a document saves stays unsaved and is not reloaded over', async ({ page }) => {
  await open(page, '#/');
  await patchApi(page, `api.onDocProgress = (cb) => { globalThis.progress = cb; return () => {}; };
    api.docSaveMd = (id) => new Promise((done) => { globalThis.done = async () => done(await api.docGet(id)); });`);
  const doc = await page.evaluate(async () => {
    const path = '/src/main/api/index.ts';
    const { api } = await import(path);
    return (await api.docList('01JC8Z3K6Q9X2M4N7R5T0V0001')).find((d: { status: string }) => d.status === 'ready').id as string;
  });
  await go(page, `#/doc/${doc}`);
  await page.getByRole('button', { name: 'Edit', exact: true }).click();
  const editor = page.locator('.cm-content, textarea.fb').first();
  await editor.click();
  await page.keyboard.type('alpha ');
  await page.getByRole('button', { name: 'Save', exact: true }).click();
  await editor.click();
  await page.keyboard.type('omega ');
  await page.evaluate(() => globalThis.done());
  await expect(page.getByText('Saved. The document')).toBeVisible();
  await expect(page.locator('.dirty')).toBeVisible();
  await page.evaluate((id) => globalThis.progress({ doc: id, status: 'ready', error: null, done: 0, total: 0 }), doc);
  await page.waitForTimeout(500);
  await expect(editor).toContainText('omega');
  await expect(page.locator('.dirty')).toBeVisible();
});
test('the guide does not call the whole system the default while one app is selected', async ({ page }) => {
  await open(page, '#/onboarding/2');
  await expect(page.locator('.opt', { hasText: 'One app' })).toHaveAttribute('aria-checked', 'true');
  await expect(page.locator('.lead')).not.toContainText('selected by default');
});


test('the live page shows a call being saved, not one being recorded', async ({ page }) => {
  await open(page, '#/');
  await page.locator('.side .nc button.btn.primary').click();
  await page.getByTestId('start-listen').click();
  await page.locator('.np button.btn.primary').click();
  await page.locator('.recpill').getByRole('button', { name: 'Open' }).click();
  const bar = page.locator('.livebar');
  await expect(bar.locator('.rdot')).toHaveClass(/pulse/);
  await patchApi(page, 'api.sessionStop = () => new Promise(() => {});');
  await bar.locator('button.stop').click();
  await expect(bar.locator('button.stop')).toBeDisabled();
  await expect(bar.locator('button.stop')).toContainText('Saving');
  await expect(page.getByTestId('mic-auto')).toBeDisabled();
  await expect(page.getByTestId('mic-toggle')).toBeDisabled();
  await expect(bar.locator('.rdot')).not.toHaveClass(/pulse/);
  await expect(bar).not.toContainText('Recording');
});

test('reset keeps the unsaved text of an own open style and replaces that of a built-in one', async ({ page }) => {
  await open(page, '#/settings/templates');
  const reset = async () => {
    await page.getByRole('button', { name: 'Reset to defaults' }).click();
    await page.locator('.modal').getByRole('button', { name: 'Reset' }).click();
    await expect(page.locator('.modal')).toHaveCount(0);
  };
  await row(page, 'objection').click();
  await instruction(page).fill('my own words');
  await reset();
  await expect(instruction(page)).toHaveValue('my own words');
  await row(page, 'brief').click();
  const original = await instruction(page).inputValue();
  await instruction(page).fill('changed');
  await reset();
  await expect(instruction(page)).toHaveValue(original);
});

test('the first edit of a style survives leaving the page', async ({ page }) => {
  await open(page, '#/settings/templates');
  await row(page, 'brief').click();
  await instruction(page).fill('only edit');
  await go(page, '#/settings/general');
  await expect(page.locator('[data-testid=tpl-list]')).toHaveCount(0);
  await go(page, '#/settings/templates');
  await expect(page.locator('[data-tpl=brief] .nm')).toContainText('Unsaved');
  await row(page, 'brief').click();
  await expect(instruction(page)).toHaveValue('only edit');
});
