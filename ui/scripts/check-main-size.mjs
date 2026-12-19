// Main-window first-load budget. The entry file alone is not the real cost: code that the entry imports statically
// (shared chunks) loads with it. This follows main.html -> entry -> its static imports (never `import()`), and checks
// the gzip sum. Lazy screens (settings, call page, ...) are separate chunks and do not count; if the sum grows back,
// move the new code behind `import()` (see src/main/lazy.ts) instead of raising the limit.
import { readdirSync, readFileSync } from 'node:fs';
import { gzipSync } from 'node:zlib';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

export const LIMIT_KB = 150;

/** Static-import closure of the main entry: Map<file, gzip bytes>. */
export function closure(dist) {
  const html = readFileSync(join(dist, 'main.html'), 'utf8');
  const entry = /src="\.?\/?(assets\/main-[^"]+\.js)"/.exec(html)?.[1];
  if (!entry) throw new Error('main.html has no assets/main-*.js entry; run `pnpm build` first');
  const seen = new Map();
  const walk = (f) => {
    if (seen.has(f)) return;
    const src = readFileSync(join(dist, f), 'utf8');
    seen.set(f, gzipSync(src, { level: 9 }).length);
    // static `import ... from "./x.js"`, `export ... from "./x.js"`, bare `import "./x.js"`; `import("./x.js")` is lazy and excluded
    for (const m of src.matchAll(/(?:^|[;}\n])(?:import|export)[^;"'()]*?from\s*"\.\/([^"]+\.js)"|(?:^|[;}\n])import\s*"\.\/([^"]+\.js)"/g)) walk('assets/' + (m[1] ?? m[2]));
  };
  walk(entry);
  return seen;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const dist = join(fileURLToPath(new URL('..', import.meta.url)), 'dist');
  const files = closure(dist);
  const total = [...files.values()].reduce((a, b) => a + b, 0);
  for (const [f, n] of files) console.log(`  ${(n / 1000).toFixed(2).padStart(7)} kB  ${f}`);
  const leaked = readdirSync(join(dist, 'assets')).filter((f) => /mock|fixtures/i.test(f) || (f.endsWith('.js') && readFileSync(join(dist, 'assets', f), 'utf8').includes('Быстрый созвон с подрядчиком')));
  if (leaked.length) {
    console.error(`demo fixtures leaked into the production build: ${leaked.join(', ')}`);
    process.exit(1);
  }
  const kb = total / 1000;
  console.log(`main window first load (entry + static chunks, gzip): ${kb.toFixed(2)} kB of ${LIMIT_KB} kB`);
  if (kb > LIMIT_KB) {
    console.error(`over budget by ${(kb - LIMIT_KB).toFixed(2)} kB: lazy-load the new code with import() instead of growing the first-load path`);
    process.exit(1);
  }
}
