import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { chmodSync, copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { after, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { clicksOk, drawnProblem, fullScreenPlace, fullScreenProblem, changedPixels, MIN_CHANGED } from './qa/film-verdict.mjs';
import { QA_MARKERS, qaMarkersIn } from './qa/qa-channel.mjs';
import { echoMeasured, exitCode, notCheckedList, permissionVerdicts, savedCallProblem, workerVersionOk, NOT_CHECKED } from './qa/verdict.mjs';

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

const STT = 'workers/lowk-stt-worker/target/release/build/x/out/build/CMakeCache.txt';
const EMBED = 'workers/lowk-embed-worker/.build/out/CMakeCache.txt';
const isa = (files) => bash(tree(files, ['tools/check-worker-isa.sh']), ['tools/check-worker-isa.sh']);
const OFF = 'GGML_NATIVE:BOOL=OFF\n';

test('worker ISA: passes only when both workers were measured', () => {
  assert.equal(isa({ [STT]: OFF, [EMBED]: OFF }).status, 0);
  assert.equal(isa({ [STT]: OFF, [EMBED]: 'GGML_NATIVE:BOOL=ON\n' }).status, 1);
  for (const files of [{}, { [STT]: OFF }, { [STT]: OFF, [EMBED]: 'CMAKE_BUILD_TYPE:STRING=Release\n' }]) {
    const r = isa(files);
    assert.equal(r.status, 2);
    assert.match(r.stderr, /not checked/);
  }
});

const guardTree = (cargo) => {
  const dir = tree({
    justfile: '',
    '.github/workflows/ci.yml': '',
    'crates/lowk-app/Cargo.toml': '',
    'crates/lowk-app/src/lib.rs': '#[cfg(all(feature = "qa", not(debug_assertions)))]\n',
    'crates/lowk-input/src/platform/win.rs': 'kb.flags.0 & LLKHF_INJECTED\n',
    'bin/cargo': `#!/bin/sh\n${cargo}\n`,
  }, ['tools/qa/check-no-qa-release.sh']);
  chmodSync(join(dir, 'bin/cargo'), 0o755);
  return dir;
};
const guard = (cargo, env) => {
  const dir = guardTree(cargo);
  return bash(dir, ['tools/qa/check-no-qa-release.sh'], { PATH: `${join(dir, 'bin')}:${process.env.PATH}`, ...env });
};

test('qa guard: ok only when the release build refuses the qa feature', () => {
  const refused = guard('echo "error: the qa feature is for debug QA builds only" >&2; exit 101');
  assert.equal(refused.status, 0, refused.stdout);
  assert.match(refused.stdout, /qa guard: ok/);
  assert.equal(guard('exit 0').status, 1);
  assert.equal(guard('echo "error: no such directory" >&2; exit 101').status, 1);
  const skipped = guard('exit 0', { QA_GUARD_COMPILE: '0' });
  assert.equal(skipped.status, 0);
  assert.match(skipped.stdout, /not checked/);
  assert.doesNotMatch(skipped.stdout, /qa guard: ok/);
});

test('qa channel markers exist only in the qa source and are found in a binary', () => {
  assert.match(readFileSync(join(root, 'crates/lowk-app/src/lib.rs'), 'utf8'), /#\[cfg\(feature = "qa"\)\]\r?\nmod qa;/);
  for (const m of QA_MARKERS) {
    const found = spawnSync('git', ['grep', '--untracked', '-lF', '-e', m, '--', 'crates'], { cwd: root, encoding: 'utf8' });
    assert.equal(found.stdout, 'crates/lowk-app/src/qa.rs\n', `${m} must be in qa.rs and in no other source`);
  }
  assert.deepEqual(qaMarkersIn(Buffer.from(`\0\0${QA_MARKERS[0]}\0`)), [QA_MARKERS[0]]);
  assert.deepEqual(qaMarkersIn(Buffer.from('a release binary')), []);
});

test('the startup permission line the app writes is read, and its absence is noticed', () => {
  const line = 'INFO lowk: startup: permissions microphone=Granted system_audio=Unknown screen_recording=NotDetermined input_monitoring=Denied accessibility=NotApplicable';
  assert.deepEqual(permissionVerdicts(line).map((p) => p.verdict), ['PASS', 'INFO', 'NEEDS-GRANT', 'NEEDS-GRANT', 'INFO']);
  assert.equal(permissionVerdicts('startup: engine version=1'), undefined);
});

test('a skipped measurement is never a pass', () => {
  assert.equal(exitCode([true, true]), 0);
  assert.equal(exitCode([true, null]), NOT_CHECKED);
  assert.equal(exitCode([null, false]), 1);
  assert.equal(exitCode([]), NOT_CHECKED);
  assert.equal(notCheckedList([], 2), '');
  assert.match(notCheckedList(['echo'], 2), /^not checked:\n  - echo$/);
  assert.match(notCheckedList([], 0), /nothing was checked/);
  assert.equal(echoMeasured(0, 5, true), null);
  assert.equal(echoMeasured(0, 5, false), false);
  assert.equal(echoMeasured(2, 5, false), true);
});

const W = 100, H = 80, FRAME = { x: 20, y: 20, w: 60, h: 40 };
const TEXT = [{ text: 'answer', x: 10, y: 10, w: 30, h: 12, wanted: true }];
function image(backdrop, withText) {
  const px = new Uint8Array(W * H).fill(backdrop);
  if (withText) for (let y = 30; y < 42; y++) for (let x = 30; x < 60; x += 2) px[y * W + x] = 230;
  return { px, w: W, h: H };
}
const over = (shot, texts = TEXT) => fullScreenProblem(shot, FRAME, 60, texts, FRAME.x, FRAME.y);

test('full screen: the overlay must be seen over the full-screen app', () => {
  assert.equal(over(image(60, true)), null);
  assert.match(over(image(60, false)), /overlay is not on screen/);
  assert.match(over(image(200, true)), /full-screen app is not what is on screen/);
  assert.match(over(image(60, true), []), /overlay is not on screen/);
});

test('full screen: judged only when the system reports it, and only on page content', () => {
  const space = { fullscreen: true, x: 0, y: 0, w: 1500, h: 1000 };
  const frame = { x: 200, y: 600, w: 600, h: 300 };
  assert.deepEqual(fullScreenPlace(space, frame), { region: { x: 140, y: 540, w: 720, h: 420 } });
  assert.match(fullScreenPlace(null, frame).unchecked, /did not report/);
  assert.match(fullScreenPlace({ ...space, fullscreen: false }, frame).unchecked, /not in a full-screen Space/);
  assert.match(fullScreenPlace(space, { ...frame, y: 40 }).unchecked, /page area/);
  assert.match(fullScreenPlace({ ...space, x: 1920 }, frame).unchecked, /page area/);
});

test('film: clicks are judged only with the cursor where the spot needs it', () => {
  const frame = { x: 100, y: 50, w: 600, h: 300 };
  const on = (ignores_mouse) => ({ cursor: [400, 110], ignores_mouse });
  const off = (ignores_mouse) => ({ cursor: [400, 25], ignores_mouse });
  assert.equal(clicksOk(on(false), frame, false), true);
  assert.equal(clicksOk(on(true), frame, false), false);
  assert.equal(clicksOk(off(true), frame, false), null);
  assert.equal(clicksOk(off(true), frame, true), true);
  assert.equal(clicksOk(off(false), frame, true), false);
  assert.equal(clicksOk(on(false), frame, true), null);
  assert.equal(clicksOk({ cursor: null, ignores_mouse: false }, frame, false), null);
});

test('film: header text alone and an unchanged picture do not pass', () => {
  const header = [{ ...TEXT[0], wanted: false }];
  assert.match(drawnProblem(image(60, true), header, 20, 20), /expected text is not in/);
  assert.equal(drawnProblem(image(60, true), TEXT, 20, 20), null);
  assert.ok(changedPixels(image(60, true).px, image(60, true).px) < MIN_CHANGED);
  assert.ok(changedPixels(image(60, false).px, image(200, false).px) >= MIN_CHANGED);
});

const PUBKEY = 'dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDdENjYxOTcxQjUwQ0E1QzcKUldUSHBReTFjUmxtZlZzNjVVdVFsRlFoYzM3RXlFdUpJMWZVNkZZQktNSXAzVmxNOW5nWlhWRlEK';
const OTHER_PUBKEY = 'dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEY1MjNERkFBMkZEN0JCRUYKUldUdnU5Y3ZxdDhqOWQ2YlVFc2JIRjNNbXQ4Sm1SQXpmNTU1WHRFRm9kK2NMb3VQaktKM2diQXoK';
const SIGNATURE = 'dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVUSHBReTFjUmxtZlg4SXdoeHZuQ3pqM2NER0dPQVBHWWZicXVscDQzSnRIRmtsRVF0SFllai9qN09mMFhrdlcyaGpYT1lUdjlwY1c1bXBQNGxweEthZ1U0QnlWT0xtcXcwPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk4MTM5OTIxCWZpbGU6YXBwLXNldHVwLmV4ZQl2ZXJzaW9uOjAuMS4zCjY4aFRPSmVtSUd3cFlINU91QUV2SlhpL2FBbEt6U2ZvY1QzSGpLNUZxc2RhbE91TmtjTWFlTmtyclBGU25iajE2OUFyeURIeiszUnhGSEprYkxWeUJnPT0K';
const signature = (content, pubkey, version) => {
  const dir = tree({ 'app-setup.exe': content, 'app-setup.exe.sig': SIGNATURE });
  return spawnSync('node', [join(root, 'tools/release/check-signature.mjs'), join(dir, 'app-setup.exe'), pubkey, version], { encoding: 'utf8' }).status;
};

test('updater signature: the key, the file and the version must all match', () => {
  assert.equal(signature('installer\n', PUBKEY, '0.1.3'), 0);
  assert.equal(signature('installer\nx', PUBKEY, '0.1.3'), 1);
  assert.equal(signature('installer\n', OTHER_PUBKEY, '0.1.3'), 1);
  assert.equal(signature('installer\n', PUBKEY, '0.1.4'), 1);
});

test('release check: a tagged version is refused while [Unreleased] has entries', () => {
  const release = (unreleased, ...tag) => {
    const dir = tree({
      'Cargo.toml': '[workspace.package]\nversion = "1.0.0"\n',
      'ui/package.json': '{\n  "version": "1.0.0",\n}\n',
      'workers/w/Cargo.toml': '[package]\nversion = "1.0.0"\n',
      'crates/c/Cargo.toml': '[package]\nversion.workspace = true\n',
      'tools/xtask/Cargo.toml': '[package]\nversion.workspace = true\n',
      'CHANGELOG.md': `# Changelog\n\n## [Unreleased]\n${unreleased}\n## [1.0.0]\n\n- shipped\n`,
    }, ['tools/release/check-versions.sh']);
    return bash(dir, ['tools/release/check-versions.sh', ...tag]);
  };
  const left = release('\n### Fixed\n- not in any version\n', 'v1.0.0');
  assert.equal(left.status, 1);
  assert.match(left.stderr, /Unreleased/);
  assert.equal(release('', 'v1.0.0').status, 0);
  assert.equal(release('\n### Added\n\n', 'v1.0.0').status, 0);
  assert.equal(release('\n- not in any version\n').status, 0);
});

test('bundle: the STT worker must answer with the bundle version', () => {
  assert.equal(workerVersionOk('lowk-stt-worker 0.1.3\n', '0.1.3'), true);
  assert.equal(workerVersionOk('lowk-stt-worker 0.0.1\n', '0.1.3'), false);
  assert.equal(workerVersionOk('', '0.1.3'), false);
  assert.equal(workerVersionOk('lowk-stt-worker \n', ''), false);
});

const tools = (files, scripts, fakes) => {
  const dir = tree({ ...files, ...Object.fromEntries(Object.entries(fakes).map(([n, body]) => [`bin/${n}`, `#!/usr/bin/env bash\nset -eu\n${body}\n`])) }, scripts);
  for (const path of [...Object.keys(fakes).map((n) => `bin/${n}`), ...scripts]) chmodSync(join(dir, path), 0o755);
  const run = (script, env = {}) => bash(dir, ['-c', `PATH="$PWD/bin:$PATH" HOME="$PWD" ${script}`], env);
  return { dir, run };
};

const LEFTOVER = 'workers/lowk-stt-worker/target/release/lowk-stt-worker';
const FAKE_RUSTC = 'echo "host: aarch64-apple-darwin"';
const FAKE_CARGO = `out="\${CARGO_TARGET_DIR:-workers/lowk-stt-worker/target}"
while [ $# -gt 0 ]; do [ "$1" = --target-dir ] && out="$2"; shift; done
[ -n "\${NOTHING_BUILT:-}" ] && exit 0
mkdir -p "$out/release"
echo fresh > "$out/release/lowk-stt-worker"`;

test('speech worker: only what this build made is staged, wherever CARGO_TARGET_DIR points', () => {
  for (const target of ['', 'elsewhere', join(tmpdir(), 'lowk-checks-absolute-target')]) {
    const { dir, run } = tools({ [LEFTOVER]: 'leftover\n' }, ['tools/build-worker.sh', 'tools/worker-isa-flags.sh'], { rustc: FAKE_RUSTC, cargo: FAKE_CARGO });
    if (target.startsWith(tmpdir())) temps.push(target);
    const r = run('tools/build-worker.sh', { CARGO_TARGET_DIR: target });
    assert.equal(r.status, 0, r.stderr);
    assert.equal(readFileSync(join(dir, 'crates/lowk-app/binaries/lowk-stt-worker-aarch64-apple-darwin'), 'utf8'), 'fresh\n', `CARGO_TARGET_DIR=${target}`);
  }
  const { run } = tools({ [LEFTOVER]: 'leftover\n' }, ['tools/build-worker.sh', 'tools/worker-isa-flags.sh'], { rustc: FAKE_RUSTC, cargo: FAKE_CARGO });
  assert.notEqual(run('tools/build-worker.sh', { NOTHING_BUILT: '1' }).status, 0);
});

test('embed worker: built on every run, and a new llama.cpp tag is fetched again', () => {
  const { dir, run } = tools({}, ['tools/build-embed-worker.sh', 'workers/lowk-embed-worker/build.sh', 'tools/worker-isa-flags.sh'], {
    rustc: FAKE_RUSTC,
    git: 'mkdir -p "${@: -1}/.git"; [ -z "${CLONE_DIES:-}" ] || exit 1; echo "$5" > "${@: -1}/tag"',
    cmake: '[ "$1" = --build ] || exit 0; echo "${@: -1}" > jobs; mkdir -p .build/out; cp .build/llama.cpp/tag .build/out/llama-server',
  });
  const staged = () => readFileSync(join(dir, 'crates/lowk-app/binaries/lowk-embed-worker-aarch64-apple-darwin'), 'utf8');
  for (const tag of ['v1', 'v2']) {
    const r = run('tools/build-embed-worker.sh', { LLAMA_CPP_TAG: tag });
    assert.equal(r.status, 0, r.stderr);
    assert.equal(staged(), `${tag}\n`);
  }
  assert.notEqual(run('tools/build-embed-worker.sh', { LLAMA_CPP_TAG: 'v3', CLONE_DIES: '1' }).status, 0);
  const again = run('tools/build-embed-worker.sh', { LLAMA_CPP_TAG: 'v3', CARGO_BUILD_JOBS: '3' });
  assert.equal(again.status, 0, again.stderr);
  assert.equal(staged(), 'v3\n');
  assert.equal(readFileSync(join(dir, 'workers/lowk-embed-worker/jobs'), 'utf8'), '3\n');
});

test('a saved call keeps its end, its duration and every line heard before leaving', () => {
  const heard = ['Привет, начнём.', 'Ага.'];
  const md = '---\nlowk: 1\ntype: call\nid: "01A"\nstarted: "2026-01-01T10:00:00+03:00"\nended: "2026-01-01T10:00:05+03:00"\nduration_s: 5\n---\n\n# Demo\n\n## Summary\n\n## Transcript\n\n[00:00:01] **Система:** Привет, начнём.\n\n[00:00:03] **Я:** Ага.\n';
  assert.equal(savedCallProblem(md, heard), null);
  for (let cut = 0; cut < md.length; cut++) assert.notEqual(savedCallProblem(md.slice(0, cut), heard), null, `cut at ${cut}`);
  assert.equal(savedCallProblem(md.replace(/^ended: .*\n/m, ''), heard), 'no ended');
  assert.equal(savedCallProblem(md.replace(/^duration_s: .*\n/m, ''), heard), 'no duration_s');
  assert.match(savedCallProblem(md, [...heard, 'пропавшая строка']), /^lost 1 of 3/);
  assert.match(savedCallProblem(md, []), /^nothing was heard/);
});
