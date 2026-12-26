import { spawnSync } from 'node:child_process';

export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

export const lowkRunning = () => spawnSync('pgrep', ['-f', 'Lowk.app/Contents/MacOS/lowk']).status === 0;

export function openQa(app, env) {
  const port = 19000 + Math.floor(Math.random() * 1000);
  const token = crypto.randomUUID();
  const all = { LOWK_QA_MULTI: '1', LOWK_NO_KEYCHAIN: '1', LOWK_NO_WARMUP: '1', LOWK_QA_PORT: String(port), LOWK_QA_TOKEN: token, ...env };
  spawnSync('open', ['-n', ...Object.entries(all).flatMap(([k, v]) => ['--env', `${k}=${v}`]), app], { stdio: 'inherit' });
  return async (line) => (await fetch(`http://127.0.0.1:${port}/cmd`, { method: 'POST', headers: { 'X-Lowk-Qa-Token': token }, body: line })).text();
}
