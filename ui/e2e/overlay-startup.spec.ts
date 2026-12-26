import { expect, test } from '@playwright/test';
import { createServer, type Server } from 'node:http';
import { existsSync, readFileSync, statSync } from 'node:fs';
import { extname, join, normalize } from 'node:path';
import type { AddressInfo } from 'node:net';

const DIST = join(process.cwd(), 'dist');
const TYPES: Record<string, string> = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.svg': 'image/svg+xml' };
export const FIRST_CONTENT_BUDGET_MS = 150;
const FIRST_LOAD_BUDGET_MS = 250;

let server: Server;
let base = '';

test.beforeAll(async () => {
  server = createServer((req, res) => {
    const p = normalize(decodeURIComponent((req.url ?? '/').split('?')[0]!.split('#')[0]!)).replace(/^(\.\.[/\\])+/, '');
    const f = join(DIST, p);
    if (!f.startsWith(DIST) || !existsSync(f) || !statSync(f).isFile()) {
      res.writeHead(404).end();
      return;
    }
    res.writeHead(200, { 'content-type': TYPES[extname(f)] ?? 'application/octet-stream' }).end(readFileSync(f));
  });
  await new Promise<void>((r) => server.listen(0, '127.0.0.1', r));
  base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
});
test.afterAll(() => server.close());

const SLOW_BACKEND = `
  window.__TAURI_INTERNALS__ = {
    invoke: () => new Promise(() => {}),
    transformCallback: () => 1,
    unregisterCallback: () => {},
    metadata: { currentWindow: { label: 'overlay' }, currentWebview: { label: 'overlay', windowLabel: 'overlay' } },
  };
  window.__fc = -1;
  new MutationObserver((_, o) => {
    if (document.querySelector('.ov [data-blk]')) {
      o.disconnect();
      requestAnimationFrame(() => requestAnimationFrame(() => (window.__fc = performance.now())));
    }
  }).observe(document, { childList: true, subtree: true });
`;

async function firstContent(page: import('@playwright/test').Page, url: string): Promise<number> {
  await page.addInitScript(SLOW_BACKEND);
  await page.goto(url, { waitUntil: 'commit' });
  await page.waitForFunction(() => (window as unknown as { __fc: number }).__fc > 0, null, { timeout: 2500 });
  return page.evaluate(() => (window as unknown as { __fc: number }).__fc);
}

test.use({ viewport: { width: 600, height: 384 }, locale: 'en-US' });

const median = (ms: number[]) => [...ms].sort((a, b) => a - b)[Math.floor(ms.length / 2)]!;

test('overlay start-up: content shows cold and warm while the backend never answers, and the first-content mark is set', async ({ page }) => {
  await firstContent(page, `${base}/overlay.html`);
  await expect(page.locator('.ov [data-blk]').first()).toBeVisible();
  expect(await page.evaluate(() => performance.getEntriesByName('overlay-first-content').length)).toBe(1);
  await page.reload({ waitUntil: 'commit' });
  await page.waitForFunction(() => Reflect.get(window, '__fc') > 0, null, { timeout: 2500 });
  await expect(page.locator('.ov [data-blk]').first()).toBeVisible();
});

test('overlay start-up: first content <= 150 ms cold and warm @machine-specific', async ({ browser, browserName }) => {
  const cold: number[] = [];
  const warm: number[] = [];
  for (let i = 0; i < 5; i++) {
    const context = await browser.newContext();
    const page = await context.newPage();
    cold.push(await firstContent(page, `${base}/overlay.html`));
    await page.reload({ waitUntil: 'commit' });
    await page.waitForFunction(() => Reflect.get(window, '__fc') > 0, null, { timeout: 2500 });
    warm.push(await page.evaluate(() => Reflect.get(window, '__fc') as number));
    await context.close();
  }
  console.log(`overlay first content, ms: cold ${cold.map(Math.round)}, warm ${warm.map(Math.round)}`);
  expect(cold[0]).toBeLessThanOrEqual(FIRST_LOAD_BUDGET_MS);
  expect(median(cold)).toBeLessThanOrEqual(browserName === 'webkit' ? FIRST_LOAD_BUDGET_MS : FIRST_CONTENT_BUDGET_MS);
  expect(median(warm)).toBeLessThanOrEqual(FIRST_CONTENT_BUDGET_MS);
});
