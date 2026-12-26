#!/usr/bin/env node
import { spawn, spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
import { MIN_CHANGED, changedPixels, clicksOk, drawnProblem, fullScreenPlace, fullScreenProblem } from './film-verdict.mjs';
import { exitCode, notCheckedList, verdictOf } from './verdict.mjs';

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
const unchecked = [];

const sideBottom = () => ev(`window.__TAURI_INTERNALS__.invoke('overlay_layout').then((l)=>l.bottom)`);

async function film(name, ms, act, edge, dropsTo) {
  const drop = dropsTo !== undefined;
  const before = drop && await sideBottom();
  const file = join(work, `${name.replaceAll(/\W+/g, '-')}.gray`);
  const running = cmd(`film ${screen.x} ${screen.y} ${W} ${screen.h} 1 ${ms} ${file}`);
  await sleep(500);
  await act();
  const out = await running;
  if (out.startsWith('error')) throw new Error(out);
  const { w, h, at } = JSON.parse(out);
  const after = drop && await sideBottom();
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
  const wrong = seen.filter((f) => f.top >= h || (edge && (Math.abs(f[edge] - a[edge]) > 2 || f[free] < low || f[free] > high || (drop && Math.abs(f[free] - a[free]) > 2))));
  const changed = changedPixels(px.subarray(0, w * h), px.subarray((at.length - 1) * w * h));
  const bad = wrong.length || (drop ? before === dropsTo || after !== dropsTo : changed < MIN_CHANGED);
  if (bad) failed++;
  console.log(bad ? 'FAIL' : 'PASS', name, `${seen.length} frames, ${a.top}-${a.bottom} -> ${z.top}-${z.bottom}, ${changed} pixels changed${drop ? `, bottom ${before} -> ${after}, wanted ${!dropsTo} -> ${dropsTo}` : ''}`, wrong.length ? `wrong: ${wrong.slice(0, 8).map((f) => `${f.t}ms ${f.top}-${f.bottom}`).join(', ')} (${wrong.length})` : '');
  if (!keep) rmSync(file);
}

async function shoot(x, y, w, h) {
  const file = join(work, 'drawn.gray');
  const out = await cmd(`film ${x} ${y} ${w} ${h} 1 400 ${file}`);
  if (out.startsWith('error')) throw new Error(out);
  const size = JSON.parse(out);
  const px = readFileSync(file).subarray((size.at.length - 1) * size.w * size.h);
  rmSync(file);
  return { px, w: size.w, h: size.h };
}

const overlayTexts = (wanted) => ev(`(()=>{
  const el=document.querySelector('.ov');
  const ov=el.getBoundingClientRect();
  const texts=[...document.querySelectorAll('.ov *')].flatMap((e)=>{
    const own=[...e.childNodes].find((n)=>n.nodeType===3&&n.data.trim());
    if(!own||!e.checkVisibility({visibilityProperty:true,opacityProperty:true}))return [];
    const range=document.createRange();range.selectNodeContents(own);
    const r=range.getClientRects()[0];
    if(!r||r.width<4)return [];
    const c=e.closest('.body,.hist,.srcs')?.getBoundingClientRect();
    if(c&&(r.top<c.top-2||r.bottom>c.bottom+2||r.right>c.right+2))return [];
    const over=document.querySelector('.menu')?.getBoundingClientRect();
    if(over&&!e.closest('.menu')&&r.bottom>over.top&&r.top<over.bottom)return [];
    return [{text:own.data.trim().slice(0,30),x:r.left-ov.left,y:r.top-ov.top,w:r.width,h:r.height,wanted:!!e.closest(${JSON.stringify(wanted)})}];
  });
  return {ovh:ov.height,bottom:el.classList.contains('bottom'),texts};
})()`);

const report = (name, problem, count) => {
  if (problem) failed++;
  console.log(problem ? 'FAIL' : 'PASS', `${name}, ${count} pieces`, problem ?? '');
};

const drawn = async (name, wanted = '.ans .body', below = 0) => {
  const f = await frame();
  const top = Math.max(screen.y, f.y - below);
  const shot = await shoot(f.x, top, f.w, f.y + f.h - top);
  const { ovh, bottom, texts } = await overlayTexts(wanted);
  report(`${name}: every text is drawn`, drawnProblem(shot, texts, 0, (bottom ? f.y + f.h - ovh : f.y) - top), texts.length);
};

const spaceOf = (pid) => {
  const helper = join(work, 'space');
  if (!existsSync(helper) && spawnSync('swiftc', ['-O', '-o', helper, join(root, 'tools/qa/space.swift')]).status !== 0) return null;
  const out = spawnSync(helper, [String(pid)], { encoding: 'utf8' });
  return out.status === 0 ? JSON.parse(out.stdout) : null;
};

const drawnOverFullScreen = async (name, pid) => {
  const f = await frame();
  const place = fullScreenPlace(spaceOf(pid), f);
  if (place.unchecked) {
    unchecked.push(`${name}: ${place.unchecked}`);
    console.log('NOT CHECKED', name);
    return;
  }
  const { x, y, w, h } = place.region;
  const shot = await shoot(x, y, w, h);
  const { ovh, bottom, texts } = await overlayTexts('.ans .body');
  const inShot = { x: f.x - x, y: f.y - y, w: f.w, h: f.h };
  report(name, fullScreenProblem(shot, inShot, FULL, texts, inShot.x, (bottom ? f.y + f.h - ovh : f.y) - y), texts.length);
};
const ANSWER = [
  'Карта пути клиента показывает все шаги до покупки.\\n\\nЗачем она нужна:\\n- **Слабые места**: видно, где клиент ждёт.\\n- **Порядок работ**: понятно, что чинить первым.\\n1. Первый шаг, `код` в строке.\\n2. Второй шаг.\\n\\nНачните с одного пути.',
  'Сравнение:\\n\\n| Шаг | Было | Стало |\\n|---|---|---|\\n| Вход | 40 % | 55 % |\\n| Оплата | 12 % | 18 % |\\n\\nСтало лучше.',
  'Сравнение:\\n\\n| Шаг | Было | Стало | План | Кто |\\n|---|---|---|---|---|\\n| Вход | 40 % | 55 % | 60 % | Анна |\\n\\nПочти готово.\\n```\\nlet a = 1\\nlet b = 2\\n```',
];

let screen;
const GREEN = 200;
const FULL = 60;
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
      await drawn(`${edge} menu ${i}`, '.menu', 300);
      await film(`${edge} style picked ${i}`, 2000, () => click(`.menu button:nth-child(${i + 1})`), edge);
    }
    for (const mode of ['interactive', 'passive']) {
      await cmd(`mode ${mode}`);
      for (const [n, text] of ANSWER.entries()) {
        await cmd(`llm-replay text ${text}`);
        await sleep(1200);
        await ev(`(()=>{for(const s of document.querySelectorAll('.ans .s, .ans td'))s.insertAdjacentHTML('beforeend','<button class="cite" data-blk>7</button>');return 1})()`);
        await drawn(`${edge} ${mode} answer ${n + 1}`);
      }
    }
    await cmd('llm-replay 1');
    await sleep(1500);
    await film(`${edge} answer grows`, 2500, () => cmd('llm-replay 24'), edge);
    await film(`${edge} answer shrinks`, 3000, () => cmd('llm-replay 1'), edge);
  }
  for (const [name, y] of [['up', screen.y + 30], ['down', screen.y + screen.h - 290]]) {
    const from = await frame();
    await cmd(`overlay-drag 0 ${y - from.y}`);
    await sleep(400);
    await film(`drop across the middle ${name}`, 1300, () => invoke('overlay_drag_end'), name === 'up' ? 'top' : 'bottom', name === 'down');
  }
  await cmd('mode interactive');
  const { cursor } = JSON.parse(await cmd('hover-state'));
  const spots = [['under the mouse', cursor[1] - 60, false], ['away from the mouse', cursor[1] > screen.y + screen.h / 2 ? screen.y - 20 : screen.y + screen.h - 260, true]];
  for (const [name, y, want] of spots) {
    await cmd(`overlay-move ${cursor[0] - 300} ${y}`);
    await sleep(600);
    const state = JSON.parse(await cmd('hover-state'));
    const at = await frame();
    const ok = clicksOk(state, at, want);
    const line = `panel ${name}: clicks ${want ? 'pass through the empty part' : 'are taken'}`;
    if (ok === false) failed++;
    if (ok === null) unchecked.push(`${line}: the cursor was ${want ? 'on' : 'not on'} the panel`);
    console.log(verdictOf(ok), line, `cursor ${JSON.stringify(state.cursor)}, frame ${JSON.stringify(at)}, ignores_mouse ${state.ignores_mouse}`);
  }
  const { chromium } = createRequire(join(root, 'ui/package.json'))('@playwright/test');
  await cmd('mode passive');
  await cmd(`overlay-move ${screen.x} ${screen.y + screen.h - 290}`);
  await sleep(900);
  await drawn('before the full-screen switch');
  const other = spawn(chromium.executablePath(), ['--start-fullscreen', `--window-position=${screen.x},${screen.y}`, '--no-first-run', '--use-mock-keychain', '--mute-audio', `--user-data-dir=${join(work, 'browser')}`, `--app=data:text/html,<body style="background:rgb(200,${FULL},200)">`], { stdio: 'ignore' });
  try {
    await sleep(5000);
    await drawnOverFullScreen('the overlay shown before the switch stays over a full-screen app', other.pid);
  } finally {
    other.kill();
    await sleep(1500);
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
console.log(failed ? `${failed} FAILED` : unchecked.length ? 'no failures' : 'ALL PASS');
if (unchecked.length) console.log(notCheckedList(unchecked, true));
process.exit(exitCode([!failed, ...unchecked.map(() => null)]));
