import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { chmodSync, copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { after, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { QA_MARKERS, qaMarkersIn } from './qa/qa-channel.mjs';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const temps = [];
after(() => temps.forEach((d) => rmSync(d, { recursive: true, force: true })));

function tree(files, scripts = []) {
  const dir = mkdtempSync(join(tmpdir(), 'lowk-checks-'));
  temps.push(dir);
  const put = (path) => mkdirSync(dirname(join(dir, path)), { recursive: true });
  for (const [path, text] of Object.entries(files)) { put(path); writeFileSync(join(dir, path), text); }
  for (const path of scripts) { put(path); copyFileSync(join(root, path), join(dir, path)); }
  return dir;
}
const bash = (dir, args, env = {}) => spawnSync('bash', args, { cwd: dir, encoding: 'utf8', env: { ...process.env, CI: '', ...env } });

const MAC = 'Lowk-1.0.0-macos-arm64.app.tar.gz';
const WIN = 'Lowk_1.0.0_x64-setup.exe';
const SHIPPED = { [MAC]: 'm', [`${MAC}.sig`]: 'ms', [WIN]: 'w', [`${WIN}.sig`]: 'ws' };
const latest = (files) => {
  const dir = tree(files);
  return { dir, ...bash(dir, [join(root, 'tools/release/make-latest-json.sh'), dir, '1.0.0', 'v1.0.0', 'o/r']) };
};

test('latest.json lists both shipped platforms', () => {
  const r = latest(SHIPPED);
  assert.equal(r.status, 0, r.stderr);
  assert.deepEqual(Object.keys(JSON.parse(readFileSync(join(r.dir, 'latest.json'))).platforms), ['darwin-aarch64', 'windows-x86_64']);
});

for (const gone of Object.keys(SHIPPED)) {
  test(`latest.json is refused without ${gone}`, () => {
    const files = { ...SHIPPED };
    delete files[gone];
    assert.equal(latest(files).status, 3);
    assert.equal(latest({ ...SHIPPED, [gone]: '' }).status, 3);
  });
}

test('qa channel markers exist in the qa source and are found in a binary', () => {
  const source = readFileSync(join(root, 'crates/lowk-app/src/qa.rs'), 'utf8');
  for (const m of QA_MARKERS) assert.ok(source.includes(m), `${m} is gone from qa.rs`);
  assert.deepEqual(qaMarkersIn(Buffer.from(`\0\0${QA_MARKERS[0]}\0`)), [QA_MARKERS[0]]);
  assert.deepEqual(qaMarkersIn(Buffer.from('a release binary')), []);
});
