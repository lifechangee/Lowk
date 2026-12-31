import { expect, test, type Page } from '@playwright/test';

const open = (page: Page, hash: string, query = '') => page.goto(`/main.html?lang=en${query}${hash}`);

const patchApi = (page: Page, code: string) =>
  page.evaluate(async (body) => {
    const { api, CommandError } = await import('/src/main/api/index.ts');
    new Function('api', 'CommandError', body)(api, CommandError);
  }, code);

const startCall = async (page: Page) => {
  await page.locator('.side .nc button.btn.primary').click();
  await page.getByTestId('start-listen').click();
  await page.locator('.np button.btn.primary').click();
  await expect(page.locator('.recpill')).toBeVisible();
};

test('a page asked for while the window was starting is opened', async ({ page }) => {
  await open(page, '#/', '&nav=settings:hotkeys');
  await expect(page).toHaveURL(/#\/settings\/hotkeys/);
});

test('a call whose other side is not recorded says so', async ({ page }) => {
  await open(page, '#/');
  await startCall(page);
  await page.evaluate(async () => {
    const { api } = await import('/src/main/api/index.ts');
    const { session } = await import('/src/main/state.svelte.ts');
    session.sync({ ...(await api.sessionState()), system_issue: 'no_permission' });
  });
  const bar = page.getByTestId('system-issue');
  await expect(bar).toContainText('other side is not recorded');
  await bar.getByRole('button').click();
  await expect(page).toHaveURL(/#\/settings\/permissions/);
});

test('settings that cannot be saved stay announced until a save works', async ({ page }) => {
  await open(page, '#/settings/general');
  await patchApi(page, "api.realPatch = api.settingsPatch.bind(api); api.settingsPatch = () => Promise.reject(new CommandError({ code: 'io', params: {} }));");
  const flip = () => page.locator('.content [role=switch]').first().click();
  await flip();
  const bar = page.getByTestId('settings-unsaved');
  await expect(bar).toContainText('not saved');
  await page.waitForTimeout(4000);
  await expect(bar).toBeVisible();
  await expect(page.locator('.toast')).toHaveCount(0);
  await patchApi(page, 'api.settingsPatch = () => api.settingsGet();');
  await flip();
  await page.waitForTimeout(500);
  await expect(bar).toBeVisible();
  await patchApi(page, 'api.settingsPatch = api.realPatch;');
  await flip();
  await expect(bar).toHaveCount(0);
});

test('settings that were not read are announced with what may have changed', async ({ page }) => {
  await open(page, '#/', '&settings=reset');
  const bar = page.getByTestId('settings-reset');
  await expect(bar).toContainText('AI provider');
  await expect(bar).toContainText('sound source');
  await expect(bar).toContainText('microphone may be off');
  await bar.getByRole('button', { name: 'Open settings' }).click();
  await expect(page).toHaveURL(/#\/settings\/general/);
  await bar.getByRole('button', { name: 'Close' }).click();
  await expect(bar).toHaveCount(0);
  await page.reload();
  await expect(page.locator('.side')).toBeVisible();
  await expect(bar).toHaveCount(0);
});

test('lost settings are announced during onboarding too', async ({ page }) => {
  await page.goto('/main.html?lang=en&settings=reset#/onboarding/0');
  const bar = page.getByTestId('settings-reset');
  await expect(bar).toContainText('microphone may be off');
  await expect(bar.getByRole('button', { name: 'Open settings' })).toHaveCount(0);
  expect(await page.locator('.win').evaluate((el) => el.getBoundingClientRect().bottom - window.innerHeight)).toBeLessThanOrEqual(0);
  await bar.getByRole('button', { name: 'Close' }).click();
  await expect(bar).toHaveCount(0);
});

test('a start without a sound source leads to choosing one', async ({ page }) => {
  await open(page, '#/');
  await patchApi(page, "api.sessionStart = () => Promise.reject(new CommandError({ code: 'no_audio_source', params: {} }));");
  await page.locator('.side .nc button.btn.primary').click();
  await page.getByTestId('start-listen').click();
  await page.locator('.np button.btn.primary').click();
  await expect(page.locator('.toast')).toContainText('choose what to record');
  await expect(page.locator('.np')).toHaveCount(0);
  await page.locator('.toast').getByRole('button', { name: 'Choose a source' }).click();
  await expect(page.locator('.np')).toBeVisible();
});

test('a call being saved no longer looks like a recording', async ({ page }) => {
  await open(page, '#/');
  await startCall(page);
  await page.locator('.recpill').getByRole('button', { name: 'Open' }).click();
  await expect(page.locator('.recpill .rdot')).toHaveClass(/pulse/);
  await patchApi(page, 'api.sessionStop = () => new Promise(() => {});');
  await page.locator('.livebar button.stop').click();
  await expect(page.locator('.recpill .rdot')).not.toHaveClass(/pulse/);
  await expect(page.locator('.livebar')).toHaveClass(/saving/);
});

test('a folder whose card cannot be read says why it is local only', async ({ page }) => {
  await open(page, '#/folder/01JC8Z3K6Q9X2M4N7R5T0V0001', '&card=bad');
  await expect(page.getByTestId('folder-card-unreadable')).toContainText('cannot be read');
  await open(page, '#/folder/01JC8Z3K6Q9X2M4N7R5T0V0002', '&card=bad');
  await expect(page.getByRole('heading', { level: 1 })).toBeVisible();
  await expect(page.getByTestId('folder-card-unreadable')).toHaveCount(0);
});

test('a failing sound device says what to do and keeps Retry', async ({ page }) => {
  await open(page, '#/');
  await patchApi(page, "api.sessionStart = () => Promise.reject(new CommandError({ code: 'audio_device', params: {} }));");
  await page.locator('.side .nc button.btn.primary').click();
  await page.getByTestId('start-listen').click();
  await page.locator('.np button.btn.primary').click();
  await expect(page.locator('.toast')).toContainText('check that it is connected');
  await expect(page.locator('.toast').getByRole('button', { name: 'Retry' })).toBeVisible();
});

test('a failed hotkey start is announced by a window that opened after it', async ({ page }) => {
  await open(page, '#/', '&nav=notice:no_audio_source');
  await expect(page.locator('.toast')).toContainText('choose what to record');
  await page.locator('.toast').getByRole('button', { name: 'Choose a source' }).click();
  await expect(page.locator('.np')).toBeVisible();
});

test('a number or name field shows what is in force, not what was typed', async ({ page }) => {
  await open(page, '#/settings/knowledge');
  const budget = page.locator('.content input[type=number]').nth(1);
  for (const typed of ['1', '2']) {
    await budget.fill(typed);
    await budget.press('Tab');
    await expect(budget).toHaveValue('500');
  }
  await open(page, '#/settings/providers');
  const model = page.getByRole('combobox', { name: 'Model', exact: true }).or(page.locator('.content input.in').first()).first();
  const name = await model.inputValue();
  await model.fill(`  ${name}  `);
  await model.press('Tab');
  await expect(model).toHaveValue(name);
  const local = page.getByLabel('Local model name', { exact: true });
  await local.fill('  qwen3  ');
  await local.press('Tab');
  await local.fill(' qwen3 ');
  await local.press('Tab');
  await expect(local).toHaveValue('qwen3');
});

test('a folder setting that was not saved is put back', async ({ page }) => {
  await open(page, '#/folder/01JC8Z3K6Q9X2M4N7R5T0V0001');
  await patchApi(page, "api.folderUpdate = () => Promise.reject(new CommandError({ code: 'io', params: {} }));");
  const box = page.getByTestId('folder-local-only').locator('input');
  const was = await box.isChecked();
  await box.click();
  await expect(page.locator('.toast')).toBeVisible();
  await expect(box).toBeChecked({ checked: was });
  for (const id of ['folder-mic', 'folder-retx']) {
    const select = page.getByTestId(id).locator('select');
    const value = await select.inputValue();
    await select.selectOption({ index: 1 });
    await expect(select).toHaveValue(value);
  }
});

test('the answer of an older key test is not shown for a changed key', async ({ page }) => {
  await open(page, '#/');
  await patchApi(page, "api.secretStatus = async () => true; api.secretSet = async () => {}; api.secretDelete = async () => {}; api.secretCheck = () => new Promise((done) => { window.answer = () => done({ ok: false, error: { code: 'api_key_rejected', params: {}, detail: null } }); });");
  await page.evaluate(() => { location.hash = '#/settings/providers'; });
  const card = page.locator('.content .card').filter({ has: page.getByRole('button', { name: 'Remove key' }) }).first();
  const test = card.locator('.acts button').first();
  await test.click();
  await card.locator('input').fill('new-key');
  await card.getByRole('button', { name: 'Save' }).click();
  await expect(test).toBeEnabled();
  await page.evaluate(() => (window as Window & { answer?(): void }).answer?.());
  await page.waitForTimeout(300);
  await expect(card.locator('.msg')).toHaveCount(0);
  await test.click();
  await page.evaluate(() => (window as Window & { answer?(): void }).answer?.());
  await expect(card.locator('.msg')).toContainText('rejected');
  await test.click();
  await card.getByRole('button', { name: 'Remove key' }).click();
  await page.evaluate(() => (window as Window & { answer?(): void }).answer?.());
  await page.waitForTimeout(300);
  await expect(page.locator('.content .card .msg')).toHaveCount(0);
});

test('a source or page asked for while the window is open is followed', async ({ page }) => {
  await open(page, '#/');
  const routes = [
    [{ kind: 'source', source: { kind: 'doc', id: 'd1', page: 3 } }, /#\/doc\/d1.*3/],
    [{ kind: 'source', source: { kind: 'instructions', id: '01JC8Z3K6Q9X2M4N7R5T0V0001' } }, /#\/folder\/01JC8Z3K6Q9X2M4N7R5T0V0001.*instructions/],
    [{ kind: 'source', source: { kind: 'call', id: 'c1', at_s: 42 } }, /#\/call\/c1.*42/],
    [{ kind: 'settings', page: 'hotkeys' }, /#\/settings\/hotkeys/],
  ] as const;
  for (const [route, url] of routes) {
    await page.evaluate(async (r) => {
      const { api } = await import('/src/main/api/index.ts');
      api.navTake = async () => r as never;
      (api as typeof api & { emitNav(): void }).emitNav();
    }, route);
    await expect(page).toHaveURL(url);
  }
});

test('a key test that only saved the key says Saved', async ({ page }) => {
  await open(page, '#/');
  await patchApi(page, "api.secretStatus = async () => true; api.secretCheck = async () => ({ ok: true, check: 'saved' });");
  await page.evaluate(() => { location.hash = '#/settings/providers'; });
  const card = page.locator('.content .card').filter({ has: page.getByRole('button', { name: 'Remove key' }) }).first();
  await card.locator('.acts button').first().click();
  await expect(card.locator('.msg')).toHaveText('Saved');
});

test('a start refused for lack of a speech model is explained by a window that opened after it', async ({ page }) => {
  await open(page, '#/', '&nav=engine:cloud');
  await expect(page.getByRole('dialog')).toContainText('cloud');
});
