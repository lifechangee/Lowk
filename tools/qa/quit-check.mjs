#!/usr/bin/env node
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { lowkRunning, openQa, sleep } from './launch.mjs';
import { exitCode, savedCallProblem, verdictOf } from './verdict.mjs';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..');
const app = resolve(process.env.LOWK_QA_APP ?? join(root, 'target/debug/bundle/macos/Lowk.app'));
const keep = process.argv.includes('--keep');
if (process.platform !== 'darwin') { console.log('quit check is macOS only'); process.exit(0); }
if (!existsSync(app)) { console.error(`no qa bundle at ${app}: just build-qa`); process.exit(2); }
const bundled = `${realpathSync(app)}/Contents/MacOS/`;
if (lowkRunning() || spawnSync('pgrep', ['-f', `^${bundled}`]).status === 0) { console.error('another Lowk is running'); process.exit(2); }

const until = async (ms, probe) => {
  for (const end = Date.now() + ms; Date.now() < end; await sleep(100)) {
    const got = await Promise.resolve().then(probe).catch(() => null);
    if (got) return got;
  }
  return null;
};
const need = (value, message) => { if (!value) throw new Error(message); return value; };

const silence = () => {
  const data = Buffer.alloc(16000 * 2);
  const head = Buffer.alloc(44);
  head.write('RIFF', 0); head.writeUInt32LE(36 + data.length, 4); head.write('WAVEfmt ', 8); head.writeUInt32LE(16, 16);
  head.writeUInt16LE(1, 20); head.writeUInt16LE(1, 22); head.writeUInt32LE(16000, 24); head.writeUInt32LE(32000, 28);
  head.writeUInt16LE(2, 32); head.writeUInt16LE(16, 34); head.write('data', 36); head.writeUInt32LE(data.length, 40);
  return Buffer.concat([head, data]);
};

const files = (dir) => (existsSync(dir) ? readdirSync(dir, { withFileTypes: true }) : []).flatMap((e) => (e.isDirectory() ? files(join(dir, e.name)) : [join(dir, e.name)]));
const callFiles = (vault) => files(vault).filter((p) => p.endsWith('.md') && !p.slice(vault.length).includes('/.') && !basename(p).startsWith('_') && basename(p) !== 'README.md');
const journals = (vault) => files(join(vault, '.lowk/state/live')).filter((p) => p.endsWith('.jsonl') && !p.endsWith('.chat.jsonl'));
const journalLines = (path) => readFileSync(path, 'utf8').split('\n').slice(0, -1).map((l) => JSON.parse(l));

const processes = () => spawnSync('ps', ['-axo', 'pid=,ppid=,command='], { encoding: 'utf8' }).stdout.split('\n')
  .map((l) => /^\s*(\d+)\s+(\d+)\s+(.*)$/.exec(l)).filter(Boolean).map(([, pid, ppid, command]) => ({ pid: +pid, ppid: +ppid, command }));
const familyOf = (top) => {
  const all = processes();
  const family = all.filter((p) => p.pid === top);
  for (let i = 0; i < family.length; i++) family.push(...all.filter((p) => p.ppid === family[i].pid));
  return family;
};
const ours = (started) => processes().filter((p) => p.command.startsWith(bundled) || started.some((s) => s.pid === p.pid && s.command === p.command));
const survivors = (started, work) => [...ours(started), ...processes().filter((p) => p.command.includes(work))];

const end = (started) => {
  for (let i = 0; i < 50; i++) {
    const left = ours(started);
    if (!left.length) return true;
    for (const p of left) spawnSync('kill', ['-9', String(p.pid)]);
    spawnSync('sleep', ['0.1']);
  }
  return !ours(started).length;
};

let current = null;
const cleanUp = () => {
  if (!current) return true;
  const { started, work } = current;
  const ended = end(started);
  if (keep) console.log(work); else rmSync(work, { recursive: true, force: true });
  current = null;
  return ended;
};
for (const signal of ['SIGINT', 'SIGTERM']) process.on(signal, () => { cleanUp(); process.exit(1); });

async function start(work, started) {
  const cmd = openQa(app, {
    LOWK_DATA_DIR: join(work, 'data'),
    LOWK_DEMO: '1',
    LOWK_QA_ME_FILE: join(work, 'silence.wav'),
    LOWK_QA_SYSTEM_FILE: join(work, 'silence.wav'),
  });
  const pid = Number(need(await until(10_000, () => cmd('pid')), 'the app did not answer on the qa channel'));
  const own = need(familyOf(pid)[0], 'the started process is gone');
  started.push(own);
  return { cmd, pid };
}

const gone = async (pid) => need(await until(22_000, () => !processes().some((p) => p.pid === pid)), `pid ${pid} is still running`);
const quit = async ({ cmd, pid }) => { await cmd('quit').catch(() => {}); await gone(pid); };

const LEAVE = {
  'quit during a call': quit,
  'SIGTERM during a call': async ({ pid }) => { process.kill(pid, 'SIGTERM'); await gone(pid); },
  'SIGKILL during a call, then a second start': async ({ pid }) => { process.kill(pid, 'SIGKILL'); await gone(pid); },
};

async function run(name, leave) {
  const work = mkdtempSync(join(tmpdir(), 'lowk-quit-'));
  const vault = join(work, 'vault');
  const data = join(work, 'data');
  const started = [];
  const began = Date.now();
  let problem = null;
  current = { started, work };
  try {
    mkdirSync(data);
    writeFileSync(join(data, 'settings.toml'), `[onboarding]\ndone = true\nrecording_notice_ack = true\n[vault]\npath = "${vault}"\n[overlay]\nadaptive_scrim = false\n`);
    writeFileSync(join(work, 'silence.wav'), silence());
    const first = await start(work, started);
    await sleep(1500);
    await first.cmd('bind toggle_record down');
    await first.cmd('bind toggle_record up');
    const lines = need(await until(15_000, () => {
      const all = journals(vault).flatMap(journalLines);
      return all.filter((l) => l.e?.type === 'final').length >= 2 && all;
    }), 'the call did not put two lines into its journal');
    need(!lines.some((l) => l.t === 'end'), 'the call had already ended before leaving');
    const heard = lines.filter((l) => l.e?.type === 'final').map((l) => l.e.event.text);
    started.push(...familyOf(first.pid).slice(1));

    await leave(first);
    if (name.startsWith('SIGKILL')) {
      need(journals(vault).length === 1, 'SIGKILL left no journal to recover from');
      const second = await start(work, started);
      need(await until(10_000, () => !journals(vault).length), 'the second start did not recover the call');
      await quit(second);
    }

    const calls = callFiles(vault);
    need(calls.length === 1, `${calls.length} call files in the vault, wanted 1`);
    need(!journals(vault).length, 'an unfinished journal is left');
    const bad = savedCallProblem(readFileSync(calls[0], 'utf8'), heard);
    need(!bad, `call file: ${bad}`);
    need(await until(3000, () => !survivors(started, work).length), `left running: ${survivors(started, work).map((p) => `${p.pid} ${p.command}`).join('; ')}`);
    const log = readFileSync(join(data, 'logs/lowk.log'), 'utf8');
    const errors = log.split('\n').filter((l) => /\bERROR\b|\bPANIC\b|panicked/.test(l));
    need(!errors.length, `${errors.length} errors in the log, first: ${errors[0]}`);
    if (name.startsWith('SIGTERM')) need(log.includes('stopped by a signal'), 'the signal handler did not run');
  } catch (e) {
    problem = e.message;
  } finally {
    if (!cleanUp()) {
      console.log(verdictOf(false), name, `cannot end what this run started, stopping: ${ours(started).map((p) => p.pid).join(' ')}`, problem ?? '');
      process.exit(1);
    }
  }
  console.log(verdictOf(!problem), name, `${((Date.now() - began) / 1000).toFixed(1)} s`, problem ?? '');
  return !problem;
}

const results = [];
for (const [name, leave] of Object.entries(LEAVE)) results.push(await run(name, leave));
console.log('not covered: the tray and menu items themselves, real audio capture, a speech engine and its worker (demo call)');
process.exit(exitCode(results));
