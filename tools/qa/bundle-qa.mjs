#!/usr/bin/env node
import { spawnSync, spawn } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { qaMarkersIn } from './qa-channel.mjs';
import { exitCode, notCheckedList, permissionVerdicts, workerVersionOk } from './verdict.mjs';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..');
const target = join(root, 'target');
const APP = join(existsSync(target) ? realpathSync(target) : target, 'release/bundle/macos/Lowk.app');
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const has = (f) => process.argv.includes(f);
const results = [];
const rec = (verdict, name, detail = '') => {
  results.push({ verdict, name, detail });
  console.log(`${verdict.padEnd(11)} ${name}${detail ? '  ' + detail : ''}`);
};
const pass = (n, d) => rec('PASS', n, d);
const fail = (n, d) => rec('FAIL', n, d);
const grant = (n, d) => rec('NEEDS-GRANT', n, d);
const check = (ok, n, d) => (ok ? pass(n, ok === true ? d : ok) : fail(n, d));
const run = (c, a, o = {}) => spawnSync(c, a, { encoding: 'utf8', cwd: root, ...o });

if (process.platform !== 'darwin') { console.log('bundle QA is macOS only'); process.exit(0); }

const PRIVACY_KEYS = ['NSMicrophoneUsageDescription', 'NSAudioCaptureUsageDescription', 'NSScreenCaptureUsageDescription'];

const EXE_RE = `^${join(APP, 'Contents/MacOS/lowk').replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}( |$)`;
const other = run('pgrep', ['-fl', '/Lowk\\.app/Contents/MacOS/lowk( |$)']).stdout.split('\n').filter((l) => l && !l.includes(APP));
if (other.length) {
  console.error('another Lowk is running and would receive the real key presses of this check; quit it first:\n' + other.join('\n'));
  process.exit(2);
}
const wasRunning = run('pgrep', ['-f', EXE_RE]).status === 0;
let restoreExe = null;
if (wasRunning) {
  const ps = run('pgrep', ['-f', EXE_RE]).stdout.trim().split('\n')[0];
  restoreExe = run('ps', ['-p', ps, '-o', 'comm=']).stdout.trim();
  run('pkill', ['-f', EXE_RE]);
  await sleep(1500);
}
const restore = () => {
  if (restoreExe) {
    const app = restoreExe.includes('.app/') ? restoreExe.slice(0, restoreExe.indexOf('.app/') + 4) : APP;
    run('open', [app]);
  }
};

if (!has('--no-build')) {
  const b = spawnSync('just', ['build'], { cwd: root, stdio: 'inherit', env: { ...process.env, PATH: `${homedir()}/.cargo/bin:${homedir()}/.local/node/current/bin:${homedir()}/.local/bin:/opt/homebrew/bin:${process.env.PATH}` } });
  if (b.status !== 0) { fail('just build', `exit ${b.status}`); restore(); process.exit(1); }
}
if (!existsSync(APP)) { fail('bundle exists', APP); restore(); process.exit(1); }

const plist = (k) => run('/usr/bin/plutil', ['-extract', k, 'raw', join(APP, 'Contents/Info.plist')]);
for (const k of PRIVACY_KEYS) {
  const r = plist(k);
  check(r.status === 0 && r.stdout.trim().length > 10, `Info.plist has ${k}`, r.status === 0 ? '' : 'missing');
}
const bid = plist('CFBundleIdentifier').stdout.trim();
const cs = run('/usr/bin/codesign', ['-dv', '--verbose=4', APP]);
const ident = /^Identifier=(.*)$/m.exec(cs.stderr)?.[1];
check(ident === bid && bid.length > 0, `codesign Identifier == bundle id (${bid})`, `Identifier=${ident}`);
check(!/Info.plist=not bound/.test(cs.stderr), 'Info.plist is bound into the signature (the bundle is signed as a bundle)');
const sig = /^Signature=(.*)$/m.exec(cs.stderr)?.[1] ?? (/Authority=/.test(cs.stderr) ? 'certificate' : 'unknown');
const ver = run('/usr/bin/codesign', ['--verify', '--strict', '--verbose=1', APP]);
check(ver.status === 0, 'codesign --verify --strict', ver.stderr.trim().split('\n').pop());
const dr = run('/usr/bin/codesign', ['-d', '-r-', APP]);
const drText = (dr.stdout + dr.stderr).split('\n').find((l) => l.startsWith('designated')) ?? '';
check(drText.includes(`identifier "${bid}"`), 'designated requirement is pinned to the bundle id (stable across rebuilds, not a cdhash)', drText);
if (sig === 'adhoc') rec('INFO', 'signing identity: ad-hoc', 'set LOWK_SIGN_IDENTITY="Lowk Dev" for a stable certificate identity (docs/setup/macos-signing.md)');
else rec('INFO', `signing identity: ${sig}`);
const worker = join(APP, 'Contents/MacOS/lowk-stt-worker');
check(existsSync(worker) && run('/usr/bin/codesign', ['--verify', worker]).status === 0, 'STT worker is inside the bundle and signed');
const bundleVersion = plist('CFBundleShortVersionString').stdout.trim();
const workerVersion = run(worker, ['--version'], { timeout: 30000 }).stdout ?? '';
check(workerVersionOk(workerVersion, bundleVersion), `STT worker is the bundle's version (${bundleVersion})`, workerVersion.trim() || 'no answer');
const exe = join(APP, 'Contents/MacOS/lowk');
const bin = readFileSync(exe);
const qaFound = qaMarkersIn(bin);
check(qaFound.length === 0, 'no QA control channel in the shipped binary', qaFound.join(', '));
check(bin.includes('EchoCanceller3') || bin.includes('echo_canceller3'), 'S4: WebRTC AEC3 is linked into the bundle');

const embedWorker = join(APP, 'Contents/MacOS/lowk-embed-worker');
check(existsSync(embedWorker) && run('/usr/bin/codesign', ['--verify', embedWorker]).status === 0, 'embedder sidecar is inside the bundle and signed');
{
  const mb = (f) => (statSync(f).size / 1048576).toFixed(1);
  const du = run('du', ['-sk', APP]).stdout.split('\t')[0];
  rec('INFO', `bundle size ${(Number(du) / 1024).toFixed(0)} MB`, `lowk ${mb(exe)} MB, stt worker ${mb(worker)} MB, embed worker ${existsSync(embedWorker) ? mb(embedWorker) : '-'} MB`);
}
{
  const PINNED_SHA = '2188ac1deca4b77dffefd603c2776a9d76d9d74ec01841392982ebb840b09135';
  const modelCandidates = [process.env.LOWK_EMBED_MODEL, join(homedir(), 'Library/Application Support/DigUp/Models/embeddinggemma-2-Q8_0.gguf')].filter(Boolean);
  const model = modelCandidates.find((f) => existsSync(f) && run('shasum', ['-a', '256', f]).stdout.startsWith(PINNED_SHA));
  let liveKey = process.env.OPENROUTER_API_KEY;
  if (!liveKey && existsSync(join(homedir(), '.lowk-test-keys'))) liveKey = /^(?:export )?OPENROUTER_API_KEY=(.*)$/m.exec(readFileSync(join(homedir(), '.lowk-test-keys'), 'utf8'))?.[1]?.trim().replace(/^["']|["']$/g, '');
  const sh = mkdtempSync(join(tmpdir(), 'lowk-selfcheck-home-'));
  const args = ['--selfcheck-m2', '--fixtures', join(root, 'fixtures/ingest'), '--ocr', '--require-worker'];
  if (model) args.push('--model', model);
  if (liveKey && !has('--no-live')) args.push('--live');
  const r = spawnSync(exe, args, { encoding: 'utf8', timeout: 900000, env: { ...process.env, HOME: sh, LOWK_DATA_DIR: join(sh, 'data'), LOWK_DEV_KEYS: '1', OPENROUTER_API_KEY: liveKey ?? '' } });
  const out = (r.stdout ?? '') + (r.stderr ?? '');
  const lines = [...out.matchAll(/^CHECK (PASS|FAIL|SKIP) (.*?) :: (.*)$/gm)];
  for (const [, v, name, detail] of lines) {
    const d = detail.replace(liveKey ?? '\u0000', '<key>').slice(0, 160);
    if (v === 'PASS') pass(`docs ${name}`, d);
    else if (v === 'FAIL') fail(`docs ${name}`, d);
    else rec('SKIP', `docs ${name}`, d);
  }
  check(lines.length >= 25 && /^SELFCHECK \d+ checks, 0 failed/m.test(out) && r.status === 0, 'documents self-check of the bundle ran to the end', `exit ${r.status}, ${lines.length} checks`);
  if (!model) grant('documents semantic search with the bundled sidecar', 'no pinned EmbeddingGemma file on this Mac (set LOWK_EMBED_MODEL or install the model from the app)');
  rmSync(sh, { recursive: true, force: true });
}

{
  const models = process.env.LOWK_MODELS ?? join(homedir(), 'Library/Application Support/Lowk/models');
  const benchAudio = [process.env.LOWK_BENCH_AUDIO, join(root, 'fixtures/stt')].filter(Boolean).find((d) => existsSync(join(d, '02_them_q.m4a')));
  if (!existsSync(join(models, 'nemotron-local')) || !benchAudio) {
    grant('audio self-check (60 s mic+system+AEC from files)', `no engine models in ${models} or no fixtures/stt recordings (reference texts only are tracked) (set LOWK_BENCH_AUDIO)`);
  } else {
    const sh = mkdtempSync(join(tmpdir(), 'lowk-audio-selfcheck-'));
    const r = spawnSync(exe, ['--selfcheck-audio', '--me', join(benchAudio, '01_me_q.m4a'), '--system', join(benchAudio, '02_them_q.m4a'), '--models', models, '--seconds', '60', '--hot', '--require-aec'], { encoding: 'utf8', timeout: 900000, env: { ...process.env, HOME: sh, LOWK_DATA_DIR: join(sh, 'data'), LOWK_STT_WORKER: worker } });
    const out = (r.stdout ?? '') + (r.stderr ?? '');
    const lines = [...out.matchAll(/^CHECK (PASS|FAIL|SKIP) (.*?) :: (.*)$/gm)];
    for (const [, v, name, detail] of lines) {
      if (v === 'PASS') pass(`audio ${name}`, detail.slice(0, 160));
      else if (v === 'FAIL') fail(`audio ${name}`, detail.slice(0, 160));
      else rec('SKIP', `audio ${name}`, detail.slice(0, 160));
    }
    check(/^SELFCHECK-AUDIO ok/m.test(out) && r.status === 0 && lines.length >= 14, 'audio self-check of the bundle ran to the end (the process did not die)', `exit ${r.status}${r.signal ? ` signal ${r.signal}` : ''}, ${lines.length} checks`);
    rmSync(sh, { recursive: true, force: true });
  }
}

if (has('--no-run')) { summary(); restore(); process.exit(status()); }

const work = mkdtempSync(join(tmpdir(), 'lowk-bundle-qa-'));
const home = join(work, 'home');
const data = join(work, 'data');
mkdirSync(home, { recursive: true });
mkdirSync(data, { recursive: true });
const bindToml = (action, key) => `[[binds]]\naction = "${action}"\nswallow = false\n[binds.trigger]\nkind = "combo"\nkey = "${key}"\n[binds.trigger.mods]\nalt = false\nctrl = false\nmeta = true\nshift = true\n`;
writeFileSync(join(data, 'settings.toml'), `[onboarding]\ndone = true\nrecording_notice_ack = true\n[vault]\npath = "${work}/vault"\n` + bindToml('screenshot', 'KeyA') + bindToml('screenshot_area', 'KeyS') + bindToml('toggle_record', 'KeyR'));
const since = Date.now();
const o = run('open', ['-n', ...(has('--silent') ? ['-g'] : []), '--env', `LOWK_DATA_DIR=${data}`, '--env', `HOME=${home}`, '--env', 'LOWK_NO_WARMUP=1', APP]);
if (o.status !== 0) fail('open the bundle', o.stderr);
await sleep(9000);
const alive = run('pgrep', ['-f', EXE_RE]).status === 0;
check(alive, 'the bundle stays alive after launch (no TCC/privacy abort)');
const crash = existsSync(join(homedir(), 'Library/Logs/DiagnosticReports'))
  ? readdirSync(join(homedir(), 'Library/Logs/DiagnosticReports')).filter((f) => /^lowk.*\.(ips|crash)$/i.test(f) && statSync(join(homedir(), 'Library/Logs/DiagnosticReports', f)).mtimeMs > since)
  : [];
check(crash.length === 0, 'no crash report written during the run', crash.join(', '));

const logPath = [join(data, 'logs', 'lowk.log'), join(data, 'lowk.log')].find(existsSync) ?? join(data, 'logs', 'lowk.log');
const log = existsSync(logPath) ? readFileSync(logPath, 'utf8') : '';
check(log.length > 0, 'the bundle writes lowk.log (diagnostics for a Finder-launched app)', logPath);

const eng = /startup: engine.*/.exec(log)?.[0] ?? '';
check(/demo_allowed=false/.test(eng), 'user-facing build cannot run the demo (demo_allowed=false)', eng.replace(/\x1b\[[0-9;]*m/g, '').slice(-160));
check(/engine_ready=false/.test(eng), 'clean profile: no engine ready -> Record must show the download prompt, never fake data');

const perms = permissionVerdicts(log);
check(!!perms, 'the bundle logs its permission states at startup', perms ? '' : 'no "startup: permissions" line with all five states');
for (const { kind, state, verdict } of perms ?? []) {
  if (verdict === 'PASS') pass(`permission ${kind} granted to the bundle`);
  else if (verdict === 'INFO') rec('INFO', `permission ${kind} is ${state}`, 'cannot be known at startup');
  else grant(`permission ${kind} is ${state}`, 'grant it to Lowk in System Settings > Privacy & Security, then relaunch');
}

const applied = /binds applied.*total=(\d+).*active=(\d+)/s.exec(log);
const notActive = [...log.matchAll(/bind not fully active.*?action=(\w+) status=([^\n]*)/g)].map((m) => ({ a: m[1], s: m[2].replace(/\x1b\[[0-9;]*m/g, '') }));
check(!!applied, 'binds were applied at startup', applied ? `${applied[2]} of ${applied[1]} active` : 'no "binds applied" line');
const HOLD = new Set(['MoveHold', 'ClickHold']);
const plainBad = notActive.filter((x) => !HOLD.has(x.a));
check(plainBad.length === 0, 'plain combos (global shortcuts) work with no extra permission', plainBad.map((x) => `${x.a}:${x.s}`).join('; '));
const holdBad = notActive.filter((x) => HOLD.has(x.a));
if (holdBad.length) grant('hold / modifier-only binds (move, click-through) need Input Monitoring', holdBad.map((x) => `${x.a}:${x.s}`).join('; '));
else if (applied) pass('hold / modifier-only binds are active');

const logNow = () => (existsSync(logPath) ? readFileSync(logPath, 'utf8') : '');
const AREA_CHECK = 'area picker: the first open after launch covers its display exactly';
const key = has('--silent')
  ? { status: 1, stderr: '--silent: no key presses' }
  : run('osascript', ['-e', 'tell application "System Events" to key code 15 using {command down, shift down}']);
if (has('--silent')) {
  rec('SKIP', 'real key presses (⌘⇧R / ⌘⇧S / ⌘⇧A)', '--silent: run without it when the keyboard may be used');
  rec('SKIP', AREA_CHECK, '--silent: opening the picker needs a real ⌘⇧A');
} else if (key.status !== 0) {
  grant(AREA_CHECK, 'opening the picker needs a real ⌘⇧A (Accessibility for this terminal)');
  grant('real key press into the bundle (⌘⇧R, Record)', `this terminal/host app has no Accessibility, so it cannot synthesize keys: ${key.stderr.trim().slice(0, 100)}`);
} else {
  await sleep(2500);
  const l = logNow();
  check(/bind event.*action=ToggleRecord phase=Down/.test(l), 'real ⌘⇧R press reaches the bundle (global shortcut works with no extra permission)');
  check(/record refused: no speech engine ready/.test(l), 'Record without an engine opens the download/cloud prompt (no demo)');
  check(!/Demo \d/.test(l) && !/lowk-demo/.test(l), 'no demo call was started');
}

{
  const st = existsSync(join(data, 'settings.toml')) ? readFileSync(join(data, 'settings.toml'), 'utf8') : '';
  const keyOf = (action) => new RegExp(`action = "${action}"[\\s\\S]*?key = "(\\w+)"`).exec(st)?.[1];
  check(keyOf('screenshot') === 'KeyS' && keyOf('screenshot_area') === 'KeyA', 'S2: swapped screenshot binds are migrated (⌘⇧S = Скриншот, ⌘⇧A = область)', `screenshot=${keyOf('screenshot')} area=${keyOf('screenshot_area')}`);
  if (key.status === 0 && !has('--silent')) {
    const press = async (code) => {
      const before = logNow().length;
      run('osascript', ['-e', `tell application "System Events" to key code ${code} using {command down, shift down}`]);
      await sleep(1500);
      return [...logNow().slice(before).matchAll(/bind event action=(\w+) phase=Down/g)].map((m) => m[1]);
    };
    const s = await press(1);
    check(s.length === 1 && s[0] === 'Screenshot', 'S2: real ⌘⇧S fires exactly Screenshot (all monitors)', `fired: ${s.join(',') || 'nothing'}`);
    const a = await press(0);
    check(a.length === 1 && a[0] === 'ScreenshotArea', 'S2: real ⌘⇧A fires exactly ScreenshotArea', `fired: ${a.join(',') || 'nothing'}`);
    const placed = /area window placed dx=(-?\d+) dy=(-?\d+) dw=(-?\d+) dh=(-?\d+)/.exec(logNow());
    if (!/screen_recording=Granted/.test(logNow())) {
      grant(AREA_CHECK, 'the picker does not open without Screen Recording');
    } else {
      check(!!placed && placed.slice(1).every((v) => Math.abs(Number(v)) <= 1), AREA_CHECK, placed ? placed[0] : 'the picker did not open');
    }
    if (placed) {
      run('osascript', ['-e', 'tell application "System Events" to key code 53']);
      await sleep(500);
    }

    const kbd = join(work, 'kbd');
    const built = run('swiftc', ['-O', '-o', kbd, join(root, 'tools/qa/kbd.swift')]);
    if (built.status !== 0) {
      grant('B: ⌘⇧S / ⌘⇧A under every keyboard layout', `kbd helper did not compile: ${(built.stderr ?? '').slice(0, 100)}`);
    } else {
      const orig = run(kbd, ['current']).stdout.trim();
      const all = run(kbd, ['list']).stdout.split('\n').map((x) => x.trim()).filter(Boolean);
      const wanted = [...new Set([orig, ...all.filter((x) => /ABC|US|Russian|Dvorak|Colemak|German|French/i.test(x))])].slice(0, 5);
      try {
        for (const id of wanted) {
          if (run(kbd, ['select', id]).status !== 0) { grant(`B: layout ${id} cannot be selected here`); continue; }
          await sleep(400);
          const before = logNow().length;
          run(kbd, ['press', '1', 'cmd,shift']);
          await sleep(1200);
          const s2 = [...logNow().slice(before).matchAll(/bind event action=(\w+) phase=Down/g)].map((m) => m[1]);
          const before2 = logNow().length;
          run(kbd, ['press', '0', 'cmd,shift']);
          await sleep(1200);
          const a2 = [...logNow().slice(before2).matchAll(/bind event action=(\w+) phase=Down/g)].map((m) => m[1]);
          check(s2.join() === 'Screenshot' && a2.join() === 'ScreenshotArea', `B: layout ${id.replace('com.apple.keylayout.', '')}: physical S key = Screenshot, A key = ScreenshotArea`, `S -> ${s2.join(',') || 'nothing'}, A -> ${a2.join(',') || 'nothing'}`);
        }
      } finally {
        if (orig) run(kbd, ['select', orig]);
      }
    }
  }
}

{
  const models = process.env.LOWK_MODELS ?? join(homedir(), 'Library/Application Support/Lowk/models');
  if (!existsSync(join(models, 'nemotron-local')) || run('which', ['afconvert']).status !== 0) {
    grant('call languages replay', `no engine models in ${models} (or no afconvert): install the engine, then rerun`);
  } else {
    const py = run('python3', [join(root, 'tools/qa/stt-lang-check.py'), '--quick', 'ru,en', 'pl,en'], { env: { ...process.env, LOWK_STT_WORKER: worker, LOWK_MODELS: models } });
    const out = (py.stdout ?? '') + (py.stderr ?? '');
    const sets = [...out.matchAll(/^SET (\S+)\s+mean CER ([\d.]+).*letters outside the set: (\d+)/gm)].map((m) => ({ set: m[1], cer: Number(m[2]), bad: Number(m[3]) }));
    check(py.status === 0 && sets.length === 2, 'call languages: bundled worker, ru+en and pl+en, no letter outside the selected set', sets.map((x) => `${x.set} cer=${x.cer} foreign=${x.bad}`).join('; ') || out.slice(-200));
    const ruen = sets.find((x) => x.set === 'ru+en');
    check(!!ruen && ruen.cer < 0.5, 'call languages: ru+en recognises the reference recordings (CER < 0.5)', ruen ? `cer=${ruen.cer}` : '');
  }
}

{
  const pids = run('pgrep', ['-f', EXE_RE]).stdout.trim().split('\n').filter(Boolean);
  check(pids.length > 0, 'the bundle is still running when the SIGTERM check starts');
  if (pids.length) {
    run('kill', ['-TERM', pids[0]]);
    await sleep(3500);
    check(run('pgrep', ['-f', EXE_RE]).status !== 0, 'SIGTERM ends the bundle by itself within 3.5 s');
    check(/stopped by a signal \(kill\/pkill\/launchd\), not a crash/.test(logNow()), 'SIGTERM is named in lowk.log (not a silent disappearance)');
  }
}
run('pkill', ['-f', EXE_RE]);
await sleep(1000);
run('/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister', ['-u', APP]);
rmSync(work, { recursive: true, force: true });
summary();
restore();
process.exit(status());

function status() {
  const oks = results.filter((r) => r.verdict !== 'INFO').map((r) => (r.verdict === 'PASS' ? true : r.verdict === 'FAIL' ? false : null));
  return exitCode(oks);
}

function summary() {
  const n = (v) => results.filter((r) => r.verdict === v).length;
  console.log(`\nbundle QA: ${n('PASS')} pass, ${n('FAIL')} fail, ${n('NEEDS-GRANT')} need a grant, ${n('SKIP')} skipped`);
  const unchecked = results.filter((r) => r.verdict === 'NEEDS-GRANT' || r.verdict === 'SKIP');
  const list = notCheckedList(unchecked.map((r) => r.name), results.length);
  if (list) console.log(list);
}
