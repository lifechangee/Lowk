#!/usr/bin/env node
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..');
const app = resolve(process.env.LOWK_QA_APP ?? join(root, 'target/debug/bundle/macos/Lowk.app'));
const keep = process.argv.includes('--keep');
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
if (process.platform !== 'darwin') { console.log('overlay film is macOS only'); process.exit(0); }
if (!existsSync(app)) { console.error(`no qa bundle at ${app}: just build-qa`); process.exit(2); }
if (spawnSync('pgrep', ['-f', 'Lowk.app/Contents/MacOS/lowk']).status === 0) { console.error('another Lowk is running'); process.exit(2); }

const work = mkdtempSync(join(tmpdir(), 'lowk-film-'));
const data = join(work, 'data');
mkdirSync(data);
writeFileSync(join(data, 'settings.toml'), `[onboarding]\ndone = true\nrecording_notice_ack = true\n[vault]\npath = "${work}/vault"\n[overlay]\nopacity = 0\nvisibility = "always"\nadaptive_scrim = false\n`);
const port = 19000 + Math.floor(Math.random() * 1000);
const token = crypto.randomUUID();
const env = { LOWK_QA_MULTI: '1', LOWK_NO_KEYCHAIN: '1', LOWK_NO_WARMUP: '1', LOWK_DATA_DIR: data, LOWK_QA_PORT: String(port), LOWK_QA_TOKEN: token };
spawnSync('open', ['-n', ...Object.entries(env).flatMap(([k, v]) => ['--env', `${k}=${v}`]), app], { stdio: 'inherit' });
const cmd = async (line) => (await fetch(`http://127.0.0.1:${port}/cmd`, { method: 'POST', headers: { 'X-Lowk-Qa-Token': token }, body: line })).text();
const ev = async (expr) => { const j = JSON.parse(await cmd(`eval overlay ${expr}`)); if (!j.ok) throw new Error(String(j.v)); return j.v; };
const invoke = (name, args = {}) => ev(`(async()=>{await window.__TAURI_INTERNALS__.invoke('${name}', ${JSON.stringify(args)});return 1})()`);
const click = (selector) => ev(`(()=>{document.querySelector(${JSON.stringify(selector)}).click();return 1})()`);
const frame = async () => JSON.parse(await cmd('overlay-frame')).frame;

const W = 600, COLUMN = 6;
let failed = 0;

async function film(name, ms, act, edge) {
  const file = join(work, `${name.replaceAll(/\W+/g, '-')}.gray`);
  const running = cmd(`film ${screen.x} ${screen.y} ${W} ${screen.h} 1 ${ms} ${file}`);
  await sleep(500);
  await act();
  const out = await running;
  if (out.startsWith('error')) throw new Error(out);
  const { w, h, at } = JSON.parse(out);
  const px = readFileSync(file);
  const seen = at.map((t, i) => {
    const on = (y) => Math.abs(px[i * w * h + y * w + COLUMN] - GREEN) > 12;
    let top = 0, bottom = h - 1;
    while (top < h && !on(top)) top++;
    while (bottom > top && !on(bottom)) bottom--;
    return { t, top, bottom };
  });
  const [a, z] = [seen[0], seen.at(-1)];
  if (a.top === 0 && a.bottom === h - 1) throw new Error(`${name}: the main window is not behind the overlay`);
  const free = edge === 'top' ? 'bottom' : 'top';
  const low = Math.min(a[free], z[free]) - 3, high = Math.max(a[free], z[free]) + 3;
  const wrong = seen.filter((f) => f.top >= h || (edge && (Math.abs(f[edge] - a[edge]) > 2 || f[free] < low || f[free] > high)));
  if (wrong.length) failed++;
  console.log(wrong.length ? 'FAIL' : 'PASS', name, `${seen.length} frames, ${a.top}-${a.bottom} -> ${z.top}-${z.bottom}`, wrong.length ? `wrong: ${wrong.slice(0, 8).map((f) => `${f.t}ms ${f.top}-${f.bottom}`).join(', ')} (${wrong.length})` : '');
  if (!keep) rmSync(file);
}

let screen;
const GREEN = 200;
try {
  for (let i = 0; i < 100; i++) { try { await cmd('pid'); break; } catch { await sleep(100); } }
  await sleep(2500);
  await cmd('exclusion off');
  await cmd('demo-start');
  await cmd('main-show');
  await sleep(66_000);
  const main = JSON.parse(await cmd('win main'));
  const bar = 40;
  screen = { x: main.x / main.scale + 200, y: main.y / main.scale + bar, h: main.h / main.scale - bar - 20 };
  await cmd(`eval main (()=>{const d=document.createElement('div');d.style='position:fixed;inset:0;z-index:99999;background:rgb(90,${GREEN},90)';document.body.append(d);return 1})()`);
  for (const edge of ['top', 'bottom']) {
    const y = edge === 'top' ? screen.y + 30 : screen.y + screen.h - 290;
    await cmd(`overlay-move ${screen.x} ${y}`);
    await cmd('mode interactive');
    await sleep(900);
    for (let i = 1; i <= 2; i++) {
      await film(`${edge} menu open ${i}`, 1300, () => click('.tpl'), edge);
      await film(`${edge} style picked ${i}`, 2000, () => click(`.menu button:nth-child(${i + 1})`), edge);
    }
    await cmd('mode passive');
    await sleep(500);
    await cmd('llm-replay 1');
    await sleep(1500);
    await film(`${edge} answer grows`, 2500, () => cmd('llm-replay 24'), edge);
    await film(`${edge} answer shrinks`, 3000, () => cmd('llm-replay 1'), edge);
  }
  for (const [name, y] of [['up', screen.y + 30], ['down', screen.y + screen.h - 290]]) {
    const from = await frame();
    await invoke('overlay_drag_start');
    await invoke('overlay_drag_to', { dx: 0, dy: y - from.y });
    await sleep(400);
    await film(`drop across the middle ${name}`, 1300, () => invoke('overlay_drag_end'), name === 'up' ? 'top' : 'bottom');
  }
  await cmd('mode interactive');
  const { cursor } = JSON.parse(await cmd('hover-state'));
  const spots = [['under the mouse', cursor[1] - 60, false], ['away from the mouse', cursor[1] > screen.y + screen.h / 2 ? screen.y - 20 : screen.y + screen.h - 260, true]];
  for (const [name, y, want] of spots) {
    await cmd(`overlay-move ${cursor[0] - 300} ${y}`);
    await sleep(600);
    const { ignores_mouse } = JSON.parse(await cmd('hover-state'));
    if (ignores_mouse !== want) failed++;
    console.log(ignores_mouse === want ? 'PASS' : 'FAIL', `panel ${name}: clicks ${want ? 'pass through the empty part' : 'are taken'}`);
  }
  const misplaced = readFileSync(join(data, 'logs/lowk.log'), 'utf8').match(/not placed as asked/g)?.length ?? 0;
  if (misplaced) failed++;
  console.log(misplaced ? 'FAIL' : 'PASS', `the system left the window where it was put, moved ${misplaced} times`);
} catch (e) {
  failed++;
  console.log('CRASH', e.stack);
} finally {
  await cmd('exclusion on').catch(() => {});
  await cmd('quit').catch(() => {});
  await sleep(1000);
  if (keep) console.log(work); else rmSync(work, { recursive: true, force: true });
}
console.log(failed ? `${failed} FAILED` : 'ALL PASS');
process.exit(failed ? 1 : 0);
