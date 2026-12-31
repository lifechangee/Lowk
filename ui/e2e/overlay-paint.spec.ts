import { expect, test } from '@playwright/test';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const css = readFileSync(fileURLToPath(new URL('../src/overlay/overlay.css', import.meta.url)), 'utf8');
const ROW = 30;
const rows: [string, string, string][] = [
  ['plain', '', ''],
  ['relative', 'position:relative', ''],
  ['transformed', 'transform:translateX(0)', ''],
  ['sticky', 'position:sticky;top:0', ''],
  ['half opaque', 'opacity:.9', ''],
  ['will change', 'will-change:transform', ''],
  ['own tone', 'position:relative', 'data-blk'],
  ['nested', '', 'data-nest'],
];

test('no element inside gradient text can vanish', async ({ page }) => {
  await page.setViewportSize({ width: 300, height: ROW * rows.length });
  const body = rows.map(([name, style, attr]) => {
    const text = attr === 'data-nest' ? `<span style="position:relative"><b style="position:relative">${name} MMMM</b></span>` : `${name} MMMM`;
    return `<div style="height:${ROW}px"><div style="${style}" ${attr}>${text}</div></div>`;
  });
  await page.setContent(`<style>${css}
    body{margin:0;background:#fff}
    .ov{position:static;border:0;border-radius:0;box-shadow:none;font:700 20px/${ROW}px monospace;--fg:0,0,0}
    .ov [data-blk]{--tx:#000;text-shadow:none}</style>
    <div class="ov"><div data-grad style="background-image:linear-gradient(90deg,#000,#000)">${body.join('')}</div></div>`);
  const png = (await page.screenshot({ animations: 'disabled' })).toString('base64');
  const ink = await page.evaluate(
    async ([data, n, h]) => {
      const img = new Image();
      img.src = `data:image/png;base64,${data}`;
      await img.decode();
      const c = document.createElement('canvas');
      c.width = img.width;
      c.height = img.height;
      const g = c.getContext('2d')!;
      g.drawImage(img, 0, 0);
      return Array.from({ length: n as number }, (_, i) => {
        const d = g.getImageData(0, i * (h as number), img.width, h as number).data;
        let dark = 0;
        for (let p = 0; p < d.length; p += 4) if (d[p]! + d[p + 1]! + d[p + 2]! < 300) dark++;
        return dark;
      });
    },
    [png, rows.length, ROW] as const,
  );
  expect(rows.map(([name], i) => [name, ink[i]! > 100])).toEqual(rows.map(([name]) => [name, true]));
});

const DARK = { tone: 'dark', rgb: '8,10,40', fg: '247,247,249', inv: '0,0,0', int: '120,160,255', mv: '255,190,90', luma: null, busy: null, scrim_min: 0 };
const LIGHT = { tone: 'light', rgb: '240,240,235', fg: '12,12,15', inv: '255,255,255', int: '20,60,160', mv: '150,70,0', luma: null, busy: null, scrim_min: 0 };

for (const [name, dark, painted] of [
  ['one tone', () => false, false],
  ['left half dark', (col: number) => col < 6, true],
] as const) {
  test(`gradient text only where the tone grid is mixed: ${name}`, async ({ page }) => {
    await page.setViewportSize({ width: 600, height: 384 });
    const cells = Array.from({ length: 96 }, (_, i) => (dark(i % 12) ? DARK : LIGHT));
    await page.addInitScript((sw) => Object.assign(window, { __swatch: sw }), { tone: { ...LIGHT, grid: { cols: 12, rows: 8, cells } }, color: '#888' });
    await page.goto('/overlay.html?still=1&bg=swatch&t=60&lang=ru&bare=1');
    await page.waitForSelector('.scrim');
    await page.waitForTimeout(600);
    const graded = await page.locator('.ov [data-gt][data-grad]').count();
    expect(graded > 0).toBe(painted);
  });
}

test('gradient text is taken off when the backdrop becomes one tone', async ({ page }) => {
  await page.setViewportSize({ width: 600, height: 384 });
  const cells = Array.from({ length: 96 }, (_, i) => (i % 12 < 6 ? DARK : LIGHT));
  await page.addInitScript((sw) => Object.assign(window, { __swatch: sw }), { tone: { ...LIGHT, grid: { cols: 12, rows: 8, cells } }, color: '#888' });
  await page.goto('/overlay.html?still=1&expose=1&bg=swatch&t=60&lang=ru&bare=1');
  const graded = page.locator('.ov [data-grad]');
  await expect.poll(() => graded.count()).toBeGreaterThan(0);
  await page.evaluate((light) => {
    const s = Reflect.get(window, '__ovStore') as { applyTone: (t: object) => void };
    s.applyTone({ ...light, grid: { cols: 12, rows: 8, cells: Array.from({ length: 96 }, () => light) } });
  }, LIGHT);
  await expect(graded).toHaveCount(0);
});
