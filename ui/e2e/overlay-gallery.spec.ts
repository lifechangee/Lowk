// Manual design-review gallery of the overlay (600x384) in every reachable state. Never part of CI:
//   GALLERY=1 pnpm --dir ui exec playwright test e2e/overlay-gallery.spec.ts --project=chromium
// Output: GALLERY_DIR (default below): <nn>-<state>-<lang>-<size>.png + index.html.
import { test, type Page } from '@playwright/test';
import { mkdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import type { OverlayStore } from '../src/overlay/store.svelte';
import type { SourceRef } from '../src/lib/ipc/bindings';

const DIR = process.env.GALLERY_DIR ?? '/private/tmp/claude-501/s/025459540078/scratchpad/gallery';
const SIZES = [14, 18] as const; // OVERLAY_STEPS: M (default, OverlaySettings::default) and XL (largest)

test.skip(process.env.GALLERY !== '1', 'manual gallery: set GALLERY=1');
test.skip(({ browserName }) => browserName !== 'chromium', 'chromium only');
test.describe.configure({ mode: 'serial' });
test.use({ viewport: { width: 600, height: 384 }, locale: 'en-US', timezoneId: 'UTC' });

interface Args {
  lang: 'ru' | 'en';
  long: string;
  refs: SourceRef[];
}
type Helpers = { say: (s: OverlayStore, stream: 'system' | 'me', utt: number, text: string) => void; ask: (s: OverlayStore, text: string, done: boolean) => void; err: (s: OverlayStore, code: string) => void };
type Setup = (s: OverlayStore, a: Args, h: Helpers) => void;
interface State {
  id: string;
  group: string;
  title: string;
  query?: string; // extra overlay.html query
  setup?: Setup;
  en?: boolean; // also render in English (the six densest)
  scrollEnd?: boolean; // scroll the answer body to its end (where the source chips live)
}

const base: SourceRef = { kind: 'doc', id: 'doc-1', folder: { kind: 'unsorted' }, title: '01_SHPARGALKA_zakrepit', at_s: null, page: 3, heading_path: [], chunk_id: 'c1', pinned: false };
const refs: SourceRef[] = [
  { ...base, kind: 'instructions', id: 'folder-1', title: 'Инструкции папки', page: null, chunk_id: null, cite: 1 },
  { ...base, cite: 2 },
  { ...base, chunk_id: 'c2', page: 5, cite: 2 },
  { ...base, id: 'doc-2', title: 'Прайс-лист 2026 (финальный)', page: null, chunk_id: 'c3', cite: 3 },
  { ...base, id: 'doc-3', title: 'Договор поставки с Acme Corp', page: 12, chunk_id: 'c4', cite: 4 },
  { ...base, id: 'doc-4', title: 'Notes', kind: 'transcript', at_s: 754, page: null, chunk_id: 'c5', cite: 5 },
];
const LONG_RU = 'Ставка по договору составляет **5%** [2], но для крупных заказов действует скидка до конца квартала [1][3]. Срок оплаты — 30 дней после приёмки [4], штраф за просрочку 0,1% в день. По предыдущему разговору вы обсуждали поэтапную поставку [5].\n\nКоротко для ответа: назовите ставку, упомяните скидку и уточните, что сроки оплаты фиксированы. Если спросят про штрафы, сошлитесь на раздел 4 договора. Дополнительно стоит предложить созвон на следующей неделе, чтобы согласовать график поставок и подтвердить объёмы на четвёртый квартал.';
const LONG_EN = 'The contract rate is **5%** [2], but a discount applies to large orders until the end of the quarter [1][3]. Payment is due 30 days after acceptance [4], with a 0.1% daily penalty for delays. In the earlier call you discussed phased delivery [5].\n\nIn short: state the rate, mention the discount and note that payment terms are fixed. If asked about penalties, refer to section 4 of the contract. It is also worth proposing a call next week to agree the delivery schedule and confirm Q4 volumes.';

/** Setups run inside the page, so their helpers come from one self-contained factory. */
const mkHelpers = () => {
  const say = (s: OverlayStore, stream: 'system' | 'me', utt: number, text: string) =>
    s.applyStt({ stream, utt, rev: 0, kind: 'final', text, lang: null, t_start_ns: 0, t_audio_end_ns: 0, t_emit_ns: 0 });
  const ask = (s: OverlayStore, text: string, done: boolean) => {
    s.applyLlm({ type: 'start', req_id: 'g', qa_id: 'q-g' as never });
    if (text) s.applyLlm({ type: 'delta', req_id: 'g', seq: 0, text });
    if (done) s.applyLlm({ type: 'done', req_id: 'g', truncated: false, usage: null });
  };
  const err = (s: OverlayStore, code: string) => {
    s.applyLlm({ type: 'start', req_id: 'g', qa_id: 'q-g' as never });
    s.applyLlm({ type: 'error', req_id: 'g', error: { code, params: {}, detail: code === 'generic' ? 'HTTP 500' : null } as never });
  };
  return { say, ask, err };
};

const STATES: State[] = [
  // --- scenarios
  { id: 'listen-quiet', group: 'Scenarios', title: 'Listen (quiet, subtitles)', query: 'scenario=listen', setup: (s, a, h) => { s.reset(); h.say(s, 'system', 1, a.lang === 'ru' ? 'Давайте посмотрим на итоги третьего квартала. Выручка выросла на 18% к прошлому кварталу, а маржа осталась стабильной.' : 'Let us look at the Q3 results. Revenue grew 18% over the previous quarter while the margin stayed stable.'); } },
  { id: 'assist-default', group: 'Scenarios', title: 'Assist (default, preloaded)', query: 'scenario=assist' },
  { id: 'run-default', group: 'Scenarios', title: 'Run (default, preloaded)', query: 'scenario=run' },
  { id: 'scenario-prompt', group: 'Scenarios', title: '«Что делаем?» prompt right after start', query: 'scenario=null&mode=interactive', setup: (s) => s.reset(), en: true },
  // --- modes
  { id: 'mode-passive', group: 'Modes', title: 'Click-through (passive)', query: 'mode=passive' },
  { id: 'mode-interactive', group: 'Modes', title: 'Interactive (Ask input row)', query: 'mode=interactive', en: true },
  { id: 'mode-moving', group: 'Modes', title: 'Moving badge', query: 'mode=moving' },
  { id: 'mode-hover', group: 'Modes', title: 'Hover (Ctrl held)', query: 'mode=hover' },
  // --- answer
  { id: 'answer-empty', group: 'Answer', title: 'Empty (no ask yet)', setup: (s, a, h) => { s.reset(); h.say(s, 'system', 1, a.lang === 'ru' ? 'А что у нас по EBITDA margin за третий квартал?' : 'What about the EBITDA margin for Q3?'); } },
  { id: 'answer-streaming', group: 'Answer', title: 'Streaming (cancel button)', query: 'mode=interactive', setup: (s, a, h) => h.ask(s, a.long.slice(0, 160), false), en: true },
  { id: 'answer-slow-6s', group: 'Answer', title: 'Slow, 6 s', setup: (s) => { s.applyLlm({ type: 'start', req_id: 'g', qa_id: 'q-g' as never }); s.backdateAsk(6000); } },
  { id: 'answer-slow-20s', group: 'Answer', title: 'Slow, 20 s (retry hint)', query: 'mode=interactive', setup: (s) => { s.applyLlm({ type: 'start', req_id: 'g', qa_id: 'q-g' as never }); s.backdateAsk(20000); } },
  { id: 'answer-long-cites', group: 'Answer', title: 'Finished long answer, citations, 6 sources', query: 'mode=interactive', setup: (s, a, h) => { s.reset(); h.say(s, 'system', 1, a.lang === 'ru' ? 'Какая у нас ставка и сроки оплаты?' : 'What is our rate and payment term?'); s.applyLlm({ type: 'start', req_id: 'g', qa_id: 'q-g' as never }); s.applyLlm({ type: 'sources', req_id: 'g', sources: a.refs, withheld: 0 }); h.ask(s, a.long, true); }, en: true },
  { id: 'answer-cancelled', group: 'Answer', title: 'Cancelled (partial text kept)', query: 'mode=interactive', setup: (s, a, h) => { h.ask(s, a.long.slice(0, 140), false); s.applyLlm({ type: 'error', req_id: 'g', error: { code: 'llm_cancelled', params: {}, detail: null } as never }); } },
  { id: 'answer-images-sent', group: 'Answer', title: 'Finished answer with «screenshots sent» chip', setup: (s, a, h) => { s.applyLlm({ type: 'start', req_id: 'g', qa_id: 'q-g' as never }); s.applyLlm({ type: 'meta', req_id: 'g', model: 'deepseek/deepseek-v4.1-flash', images: 2 } as never); h.ask(s, a.long.slice(0, 200), true); } },
  { id: 'err-api-key-missing', group: 'Answer errors', title: 'api_key_missing', query: 'mode=interactive', setup: (s, _a, h) => h.err(s, 'api_key_missing') },
  { id: 'err-provider-blocked', group: 'Answer errors', title: 'provider_blocked', query: 'mode=interactive', setup: (s, _a, h) => h.err(s, 'provider_blocked') },
  { id: 'err-local-only', group: 'Answer errors', title: 'local_only_blocked', query: 'mode=interactive', setup: (s, _a, h) => h.err(s, 'local_only_blocked') },
  { id: 'err-image-too-large', group: 'Answer errors', title: 'image_too_large', query: 'mode=interactive', setup: (s, _a, h) => h.err(s, 'image_too_large') },
  { id: 'err-no-vision', group: 'Answer errors', title: 'no_vision', query: 'mode=interactive', setup: (s, _a, h) => h.err(s, 'no_vision') },
  { id: 'err-generic', group: 'Answer errors', title: 'generic error', query: 'mode=interactive', setup: (s, _a, h) => h.err(s, 'generic') },
  { id: 'err-my-answer-empty', group: 'Answer errors', title: 'complement refusal (my_answer_empty)', setup: (s, _a, h) => h.err(s, 'my_answer_empty') },
  // --- «Мой ответ» (Assist)
  { id: 'my-before-first-ask', group: 'Мой ответ', title: 'before_first_ask', query: 'my=before_first_ask', setup: (s) => s.applyQa({ qa_id: null, state: 'before_first_ask', text: '', partial_text: '', elapsed_ms: 0, char_count: 0 }) },
  { id: 'my-listening', group: 'Мой ответ', title: 'listening', query: 'my=listening&mode=interactive', en: true },
  { id: 'my-paused', group: 'Мой ответ', title: 'paused', query: 'my=paused&mode=interactive' },
  { id: 'my-limit', group: 'Мой ответ', title: 'limit', query: 'my=limit' },
  { id: 'my-closed', group: 'Мой ответ', title: 'closed (saved)', query: 'my=closed' },
  { id: 'my-listening-long', group: 'Мой ответ', title: 'listening, long text', query: 'my=listening&mode=interactive&myText=' + encodeURIComponent('Я заранее подготовил ответ: ставка пять процентов, скидка действует до конца квартала, срок оплаты тридцать дней после приёмки, штраф ноль целых одна десятая процента в день, и ещё мы можем согласовать график поставок на следующей неделе.') },
  // --- header / footer extras
  { id: 'shots-x2', group: 'Header & notices', title: 'Screenshots queued x2 chip', setup: (s) => { s.setQueue(2, []); } },
  { id: 'capture-visible', group: 'Header & notices', title: '«Виден на записи» badge', query: 'capvis=1&mode=interactive' },
  { id: 'toast-audio-lost', group: 'Header & notices', title: 'Audio-lost toast', setup: (s) => { s.audioLost = true; } },
  { id: 'toast-flash', group: 'Header & notices', title: 'Flash toast', setup: (s, a) => { s.toast = a.lang === 'ru' ? 'Скриншот добавлен' : 'Screenshot added'; } },
  { id: 'hold-degraded', group: 'Header & notices', title: 'Hold-degraded warning', setup: (s) => { s.holdDegraded = true; } },
  { id: 'answer-long-cites-end', group: 'Answer', title: 'Same, scrolled to the end (source chips)', query: 'mode=interactive', scrollEnd: true, setup: (s, a, h) => { s.reset(); h.say(s, 'system', 1, a.lang === 'ru' ? 'Какая у нас ставка и сроки оплаты?' : 'What is our rate and payment term?'); s.applyLlm({ type: 'start', req_id: 'g', qa_id: 'q-g' as never }); s.applyLlm({ type: 'sources', req_id: 'g', sources: a.refs, withheld: 0 }); h.ask(s, a.long, true); } },
  // --- densest
  { id: 'densest', group: 'Densest', title: 'Interactive + Assist «Мой ответ» listening + long answer + 6 sources + screenshot chip + capture badge + toast', query: 'mode=interactive&my=listening&capvis=1', en: true,
    setup: (s, a, h) => {
      s.setQueue(2, []);
      s.applyLlm({ type: 'start', req_id: 'g', qa_id: 'q-g' as never });
      s.applyLlm({ type: 'meta', req_id: 'g', model: 'deepseek/deepseek-v4.1-flash', images: 2 } as never);
      s.applyLlm({ type: 'sources', req_id: 'g', sources: a.refs, withheld: 1 });
      h.ask(s, a.long, true);
      s.toast = a.lang === 'ru' ? 'Скриншот добавлен' : 'Screenshot added';
    } },
  { id: 'densest-end', group: 'Densest', title: 'Densest, answer scrolled to the end (source chips)', query: 'mode=interactive&my=listening&capvis=1', scrollEnd: true,
    setup: (s, a, h) => {
      s.setQueue(2, []);
      s.applyLlm({ type: 'start', req_id: 'g', qa_id: 'q-g' as never });
      s.applyLlm({ type: 'meta', req_id: 'g', model: 'deepseek/deepseek-v4.1-flash', images: 2 } as never);
      s.applyLlm({ type: 'sources', req_id: 'g', sources: a.refs, withheld: 1 });
      h.ask(s, a.long, true);
      s.toast = a.lang === 'ru' ? 'Скриншот добавлен' : 'Screenshot added';
    } },
];

const manifest: { file: string; group: string; title: string; lang: string; size: number }[] = [];

async function shoot(page: Page, st: State, idx: number, lang: 'ru' | 'en', px: number) {
  // URLSearchParams.get returns the FIRST value, so the per-state query must come before the defaults.
  const q = `${st.query ?? ''}&still=1&expose=1&t=60&bare=1&bg=dark&lang=${lang}&scenario=assist`;
  await page.goto(`/overlay.html?${q}`);
  await page.waitForSelector('.ov');
  await page.waitForTimeout(150);
  const a: Args = { lang, long: lang === 'ru' ? LONG_RU : LONG_EN, refs };
  await page.evaluate(({ src, mk, a, px }) => {
    const s = (window as unknown as { __ovStore: OverlayStore }).__ovStore;
    s.fontPx = px;
    if (src) new Function('s', 'a', 'h', `return (${src})(s, a, h)`)(s, a, new Function(`return (${mk})()`)());
  }, { src: st.setup?.toString() ?? null, mk: mkHelpers.toString(), a, px });
  await page.waitForTimeout(450);
  if (st.scrollEnd) {
    await page.getByTestId('ans-body').evaluate((e) => { e.scrollTop = e.scrollHeight; });
    await page.waitForTimeout(250);
  }
  // park the pointer away so no hover styles leak in
  await page.mouse.move(599, 383);
  const file = `${String(idx + 1).padStart(2, '0')}-${st.id}-${lang}-${px}px.png`;
  await mkdir(DIR, { recursive: true });
  await page.screenshot({ path: join(DIR, file) });
  manifest.push({ file, group: st.group, title: st.title, lang, size: px });
}

STATES.forEach((st, idx) => {
  for (const px of SIZES) {
    test(`${st.id} ru ${px}px`, async ({ page }) => shoot(page, st, idx, 'ru', px));
    if (st.en) test(`${st.id} en ${px}px`, async ({ page }) => shoot(page, st, idx, 'en', px));
  }
});

test('index.html', async () => {
  const groups = [...new Set(manifest.map((m) => m.group))];
  const esc = (t: string) => t.replace(/&/g, '&amp;').replace(/</g, '&lt;');
  const body = groups.map((g) => `<h2>${esc(g)}</h2><div class="grid">${manifest.filter((m) => m.group === g).map((m) => `<figure><a href="${m.file}"><img loading="lazy" src="${m.file}" width="600" height="384" alt=""></a><figcaption><b>${esc(m.title)}</b><br>${m.lang.toUpperCase()} · ${m.size}px<br><code>${m.file}</code></figcaption></figure>`).join('')}</div>`).join('');
  const html = `<!doctype html><meta charset="utf-8"><title>Overlay gallery</title><style>body{font:14px system-ui,sans-serif;background:#16171a;color:#ddd;margin:20px}h1{font-size:20px}h2{margin:28px 0 8px;border-bottom:1px solid #333;padding-bottom:4px;font-size:16px}.grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(620px,1fr));gap:16px}figure{margin:0}img{display:block;border:1px solid #444;max-width:100%;height:auto}figcaption{padding:4px 0;color:#aaa;font-size:12px}code{color:#888}a{color:inherit}</style><h1>Overlay gallery (${manifest.length} screenshots, 600x384)</h1>${body}`;
  await mkdir(DIR, { recursive: true });
  await writeFile(join(DIR, 'index.html'), html);
});
