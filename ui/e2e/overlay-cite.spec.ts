import { expect, test, type Page } from '@playwright/test';
import { mkdir } from 'node:fs/promises';
import { join } from 'node:path';
import type { OverlayStore } from '../src/overlay/store.svelte';
import type { SourceRef } from '../src/lib/ipc/bindings';

test.use({ viewport: { width: 600, height: 384 }, locale: 'en-US', timezoneId: 'UTC' });
const SHOTS = process.env.CITE_SCREENSHOT_DIR ?? 'e2e/out/cite-shots';
const base: SourceRef = { kind: 'doc', id: 'doc-1', folder: { kind: 'unsorted' }, title: '01_SHPARGALKA_zakrepit', at_s: null, page: 3, heading_path: [], chunk_id: 'c1', pinned: false };
const refs: SourceRef[] = [
  { ...base, kind: 'instructions', id: 'folder-1', title: 'Инструкции папки', page: null, cite: 1 },
  { ...base, cite: 2 },
  { ...base, chunk_id: 'c2', page: 5, cite: 2 },
  { ...base, id: 'doc-2', title: 'Прайс', page: null, cite: 3 },
];
const TEXT = 'Ставка составляет **5%** [2]. Скидка действует до конца квартала [1][3], а про сроки [9] я не уверен.';

type W = { __ovStore: OverlayStore; __ovOpened?: SourceRef[]; __copied?: string };

async function answer(page: Page) {
  await page.goto('/overlay.html?still=1&expose=1&t=60&lang=ru&bare=1&bg=dark&mode=interactive&scenario=assist');
  await page.waitForSelector('.ans .body');
  await page.evaluate(({ refs, text }) => {
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: (t: string) => { (window as unknown as W).__copied = t; return Promise.resolve(); } } });
    const s = (window as unknown as W).__ovStore;
    s.applyLlm({ type: 'start', req_id: 'c1', qa_id: 'q-c1' });
    s.applyLlm({ type: 'sources', req_id: 'c1', sources: refs, withheld: 0, unsearched: false });
    s.applyLlm({ type: 'delta', req_id: 'c1', text, seq: 0 });
    s.applyLlm({ type: 'done', req_id: 'c1', truncated: false, usage: null });
  }, { refs, text: TEXT });
  await expect(page.getByTestId('ans-footer')).toBeVisible();
}

test('answer markers are superscript buttons that open their source; chips are numbered; copy has no markers', async ({ page }, info) => {
  await answer(page);
  const body = page.getByTestId('ans-body');
  const cites = body.getByTestId('cite');
  await expect(cites).toHaveText(['2', '1', '3']);
  await expect(body.locator('.bt')).not.toContainText('[');
  await expect(body.locator('.bt b')).toHaveText('5%');
  const raised = await cites.first().evaluate((e) => e.parentElement!.getBoundingClientRect().top - e.getBoundingClientRect().top);
  expect(raised).toBeGreaterThan(0);
  const gaps = await body.evaluate((root) => {
    const bt = root.querySelector('.bt')!;
    const walker = document.createTreeWalker(bt, NodeFilter.SHOW_TEXT);
    const edge = (re: RegExp, side: 'end' | 'start') => {
      for (let n = walker.nextNode() as Text | null; n; n = walker.nextNode() as Text | null) {
        const m = re.exec(n.data);
        if (!m) continue;
        const r = document.createRange();
        const at = side === 'end' ? m.index + m[0].length : m.index;
        r.setStart(n, side === 'end' ? at - 1 : at);
        r.setEnd(n, side === 'end' ? at : at + 1);
        walker.currentNode = bt;
        return side === 'end' ? r.getBoundingClientRect().right : r.getBoundingClientRect().left;
      }
      return NaN;
    };
    const c = [...bt.querySelectorAll('.cite')].map((e) => e.getBoundingClientRect());
    return {
      word: c[1]!.left - edge(/квартала/, 'end'),
      between: c[2]!.left - c[1]!.right,
      comma: edge(/^, а про/, 'start') - c[2]!.right,
    };
  });
  expect(gaps.word).toBeLessThanOrEqual(2);
  expect(gaps.between).toBeGreaterThanOrEqual(1.5);
  expect(gaps.between).toBeLessThanOrEqual(4);
  expect(gaps.comma).toBeLessThanOrEqual(2);
  await page.screenshot({ path: join(await dir(), `cite-${info.project.name}-answer.png`) });

  await cites.nth(2).click();
  await cites.first().click();
  const opened = await page.evaluate(() => (window as unknown as W).__ovOpened!.map((s) => [s.cite, s.id, s.title]));
  expect(opened).toEqual([[3, 'doc-2', 'Прайс'], [2, 'doc-1', '01_SHPARGALKA_zakrepit']]);

  const chips = page.locator('.ans .srcs button');
  await expect(chips).toHaveText(['1 · Инструкции папки', '2 · 01_SHPARGALKA_zakrepit, стр. 3, 5', '3 · Прайс']);
  await expect(chips.last()).toBeInViewport({ ratio: 1 });
  await page.screenshot({ path: join(await dir(), `cite-${info.project.name}-footer.png`) });

  await page.getByTestId('ans-copy').click();
  const copied = await page.evaluate(() => (window as unknown as W).__copied);
  expect(copied).toBe('Ставка составляет 5%. Скидка действует до конца квартала, а про сроки я не уверен.');
});

test('a marker still being streamed is not shown, and an earlier answer\'s numbers stay clickable', async ({ page }) => {
  await answer(page);
  await page.evaluate(() => {
    const s = (window as unknown as W).__ovStore;
    s.applyLlm({ type: 'start', req_id: 'c2', qa_id: 'q-c2' });
    s.applyLlm({ type: 'sources', req_id: 'c2', sources: [], withheld: 0, unsearched: false });
    s.applyLlm({ type: 'delta', req_id: 'c2', text: 'Как и раньше [3', seq: 0 });
  });
  const text = page.getByTestId('ans-body').locator('.bt');
  await expect(text).toContainText('Как и раньше');
  await expect(text).not.toContainText('[');
  await page.evaluate(() => {
    const s = (window as unknown as W).__ovStore;
    s.applyLlm({ type: 'delta', req_id: 'c2', text: '] см. [8]', seq: 1 });
    s.applyLlm({ type: 'done', req_id: 'c2', truncated: false, usage: null });
  });
  await expect(page.getByTestId('cite')).toHaveText(['3']);
  await expect(page.locator('.ans .srcs button')).toHaveText(['3 · Прайс']);
  await expect(text).not.toContainText('[');
});

test('an answer that cites no file says so beside the text, not inside it or in the copy', async ({ page }) => {
  await answer(page);
  const mark = page.getByTestId('ans-no-files');
  await expect(mark).toHaveCount(0);
  await page.evaluate(() => {
    const s = Reflect.get(window, '__ovStore');
    s.applyLlm({ type: 'start', req_id: 'c3', qa_id: 'q-c3' });
    s.applyLlm({ type: 'sources', req_id: 'c3', sources: [], withheld: 0, unsearched: false });
    s.applyLlm({ type: 'delta', req_id: 'c3', text: 'Инфляция - это рост цен [1].', seq: 0 });
  });
  await expect(mark).toHaveCount(0);
  await page.evaluate(() => Reflect.get(window, '__ovStore').applyLlm({ type: 'done', req_id: 'c3', truncated: false, usage: null }));
  await expect(mark).toHaveText('Без ссылок на файлы');
  await expect(page.getByTestId('ans-body').locator('.bt')).not.toContainText('Без ссылок');
  await page.getByTestId('ans-copy').click();
  expect(await page.evaluate(() => Reflect.get(window, '__copied'))).toBe('Инфляция - это рост цен.');
});

async function dir() {
  await mkdir(SHOTS, { recursive: true });
  return SHOTS;
}

for (const bg of ['dark', 'light']) {
  for (const px of [12, 18]) {
    test(`a failed file search is one line at the answer, ${bg} at ${px} px`, async ({ page }, info) => {
      await page.goto(`/overlay.html?still=1&expose=1&t=60&lang=ru&bare=1&bg=${bg}&mode=interactive&scenario=assist`);
      await page.waitForSelector('.ans .body');
      await page.evaluate((px) => {
        const s = (window as Window & { __ovStore?: OverlayStore }).__ovStore!;
        s.fontPx = px;
        s.applyLlm({ type: 'start', req_id: 'u1', qa_id: 'q-u1' });
        s.applyLlm({ type: 'sources', req_id: 'u1', sources: [], withheld: 0, unsearched: true });
        s.applyLlm({ type: 'delta', req_id: 'u1', text: 'Ставка обычно около 5%, уточните в договоре.', seq: 0 });
        s.applyLlm({ type: 'done', req_id: 'u1', truncated: false, usage: null });
      }, px);
      await expect(page.getByTestId('ans-unsearched')).toHaveText('Без файлов: поиск не сработал');
      await expect(page.getByTestId('ans-unsearched')).toBeInViewport({ ratio: 1 });
      await page.screenshot({ path: join(await dir(), `unsearched-${info.project.name}-${bg}-${px}.png`) });
    });
  }
}
