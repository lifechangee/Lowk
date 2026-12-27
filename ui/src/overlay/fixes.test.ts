import { render } from 'svelte/server';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { EVENTS } from '../lib/ipc';
import { reviewText, boldParts } from '../main/workspace/review';
import Answer from './Answer.svelte';
import { answerBlocks, inlineCode } from './blocks';
import { plainAnswer } from './cite';
import { ot } from './i18n';
import { answerProblem, problems } from './problem';
import { OverlayStore } from './store.svelte';
import Subtitle from './Subtitle.svelte';
import { TauriSource } from './tauri';

const ipc = vi.hoisted(() => ({ handlers: new Map<string, (e: never) => void>(), results: {} as Record<string, unknown> }));
vi.mock('../lib/ipc', async (real) => ({
  ...(await real<typeof import('../lib/ipc')>()),
  on: (name: string, cb: (e: never) => void) => (ipc.handlers.set(name, cb), Promise.resolve(() => {})),
  commands: new Proxy({}, { get: (_, name: string) => async () => ipc.results[name] ?? (name === 'sessionState' ? { phase: 'idle' } : { status: 'error', error: { code: 'unknown', params: {} } }) }),
}));

const emit = (name: string, payload: unknown) => ipc.handlers.get(name)!(payload as never);
function live() {
  vi.stubGlobal('location', { hash: '' });
  const store = new OverlayStore();
  store.lang = 'ru';
  const source = new TauriSource();
  source.start(store);
  return { store, source };
}
beforeEach(() => {
  ipc.handlers.clear();
  ipc.results = {};
});

const answer = (s: OverlayStore, req: string, text: string) => {
  s.applyLlm({ type: 'start', req_id: req, qa_id: `q-${req}` });
  s.applyLlm({ type: 'delta', req_id: req, text });
};
const fail = (s: OverlayStore, req: string, code: string) => s.applyLlm({ type: 'error', req_id: req, error: { code: code as never, params: {}, detail: null } });

const FENCED = '```py\nx = nums[0]\n\n\tdef f(**kwargs):\n        return 2 ** 3 ** 2  [1]\n```';

describe('J1: copying never touches code', () => {
  it('keeps fenced code byte for byte and still cleans the prose around it', () => {
    expect(plainAnswer(`Вот **код** [1]:\n${FENCED}\nИтог [2].`)).toBe(`Вот код:\n${FENCED}\nИтог.`);
  });
  it('keeps an unfinished fence during streaming', () => {
    const open = '```py\na[0] = 2 ** 3 ** 2';
    expect(plainAnswer(open)).toBe(open);
  });
  it('keeps inline code, also with double backticks', () => {
    const s = 'Пиши `f(**a, **b)`, `v[1]` и ``x ` [2]``';
    expect(plainAnswer(`**Да**. ${s}`)).toBe(`Да. ${s}`);
  });
  it('follows the fence rule of the core', () => {
    for (const code of [
      '~~~\nxs[0]\n~~~',
      '````md\n```\nxs[0]\n```\nys[1]\n````',
      '> ```\n> xs[0]\n> ```',
      '- ```py\n  a[0]\n  ```',
      '1. ```py\n   a[0]\n   ```',
      '```\nxs[0]\n~~~\nys[1]\n```',
      '```\n``` not a close [1]\n```',
    ]) expect(plainAnswer(`${code}\nИтог [2].`)).toBe(`${code}\nИтог.`);
    expect(plainAnswer('```js``` done [1].\nи [2].')).toBe('```js``` done.\nи.');
    expect(plainAnswer('> ```\n> xs[0]\nИтог [2].')).toBe('> ```\n> xs[0]\nИтог.');
  });
  it('removes every marker that starts a line', () => {
    expect(plainAnswer('[1] [2] Начало\n[3] [1] [2] дальше')).toBe('Начало\nдальше');
  });
  it('draws the same code it copies', () => {
    const blocks = answerBlocks('~~~\nxs[0] = `**a**`\n~~~\nИтог', () => false);
    expect(blocks.map((b) => b.kind)).toEqual(['code', 'text']);
    expect(blocks[0]).toEqual({ kind: 'code', lines: [{ n: 0, text: 'xs[0] = `**a**`' }] });
    expect(inlineCode('a ``b ` c`` d')).toEqual([{ text: 'a ', code: false }, { text: 'b ` c', code: true }, { text: ' d', code: false }]);
  });
  it('keeps code in the copied call review and on the call page', () => {
    const labels = { title: 'T', points: 'P', questions: 'Q', hint: 'H', myAnswer: 'M', noAnswer: '-', origin: () => '' };
    const out = reviewText('c', null, [{ at_s: 0, question: 'q', answer: `**Так**:\n${FENCED}`, my_answer: null, my_answer_at_s: null }], labels, () => '0:00');
    expect(out).toContain(`   H:\nТак:\n${FENCED}\n`);
    expect(boldParts('`**a**` and **b**')).toEqual([{ b: false, t: '`**a**` and ' }, { b: true, t: 'b' }]);
    expect(boldParts(FENCED).filter((p) => p.b)).toEqual([]);
    expect(reviewText('c', '## P\n- `f(**a, **b)` is **fine**', [], labels, () => '')).toContain('- `f(**a, **b)` is fine');
  });
});

describe('J6: the ticked style is the one the core uses', () => {
  it('goes back to the scenario default in the next call, as the core does', () => {
    const { store } = live();
    const session = (phase: string) => emit(EVENTS.sessionState, { phase, scenario: 'assist' });
    session('recording');
    store.selectTemplate('factcheck');
    session('paused');
    session('recording');
    expect(store.templateId).toBe('factcheck');
    session('idle');
    session('recording');
    expect(store.templateId).toBe('brief');
  });
});

describe('J8: a typed question is kept until the core takes it', () => {
  it('stays when the command is refused and goes when it is accepted', async () => {
    const { store, source } = live();
    store.draft = 'вопрос';
    await store.submitDraft(source.submitText);
    expect(store.draft).toBe('вопрос');
    ipc.results.overlayInputSubmit = { status: 'ok', data: 'qa' };
    await store.submitDraft(source.submitText);
    expect(store.draft).toBe('');
  });
  it('comes back when the request is refused before any answer, even before the command returns', async () => {
    const s = new OverlayStore();
    s.draft = 'вопрос';
    await s.submitDraft(async () => true);
    s.applyLlm({ type: 'start', req_id: 'a', qa_id: 'q' });
    fail(s, 'a', 'api_key_missing');
    expect(s.draft).toBe('вопрос');
    await s.submitDraft(async () => {
      s.applyLlm({ type: 'start', req_id: 'b', qa_id: 'q' });
      fail(s, 'b', 'provider_blocked');
      return true;
    });
    expect(s.draft).toBe('вопрос');
    await s.submitDraft(async () => true);
    answer(s, 'c', 'ответ');
    fail(s, 'c', 'network');
    expect(s.draft).toBe('');
  });
});

describe('the health notice from the core', () => {
  it('carries the service name to the money line', () => {
    const { store } = live();
    emit(EVENTS.aiHealth, { issue: 'credit', service: 'OpenRouter' });
    expect(answerProblem(store)!.text).toBe(ot('overlay.noCredit', 'ru', { a: 'OpenRouter' }));
  });
});

describe('events that arrive before the call is recording', () => {
  const session = (phase: string) => emit(EVENTS.sessionState, { phase, scenario: 'assist' });
  const refuse = (code: string) => {
    for (const stream of ['system', 'me']) emit(EVENTS.sttError, { stream, recoverable: false, code, service: 'Soniox' });
  };
  const shown = (s: OverlayStore) => problems(s).map((p) => p.text);
  const notStarted = (s: OverlayStore) => render(Subtitle, { props: { store: s } }).body.includes(ot('overlay.sttNotStarted', 'ru'));

  for (const [code, key] of [['no_credit', 'overlay.noCredit'], ['api_key_rejected', 'overlay.badKey']] as const) {
    it(`keeps ${code} when recording starts, and the next call starts clean`, () => {
      const { store } = live();
      session('starting');
      refuse(code);
      session('recording');
      expect(shown(store)).toEqual([ot(key, 'ru', { a: 'Soniox' })]);
      expect(notStarted(store)).toBe(true);
      session('idle');
      session('starting');
      session('recording');
      expect(shown(store)).toEqual([]);
      expect(notStarted(store)).toBe(false);
    });
  }

  it('keeps the first lines', () => {
    const { store } = live();
    session('starting');
    emit(EVENTS.sttSegment, { stream: 'system', utt: 1, rev: 0, kind: 'final', text: 'первая' });
    session('recording');
    expect(store.lines.map((l) => l.text)).toEqual(['первая']);
  });

  it('a resume keeps the refusal, the answer and the clock', () => {
    const { store } = live();
    session('starting');
    session('recording');
    refuse('no_credit');
    answer(store, 'a', 'ответ');
    store.elapsedMs = 5000;
    session('paused');
    session('recording');
    expect(shown(store)).toEqual([ot('overlay.noCredit', 'ru', { a: 'Soniox' })]);
    expect(store.answer).toBe('ответ');
    expect(store.elapsedMs).toBe(5000);
  });
});

describe('F5: a speech error belongs to its stream', () => {
  const text = (stream: 'me' | 'system') => ({ stream, utt: 1, rev: 0, kind: 'final', text: 't' });
  it('is cleared only by that stream', () => {
    const { store } = live();
    emit(EVENTS.sttError, { stream: 'system', recoverable: false });
    emit(EVENTS.sttSegment, text('me'));
    expect(problems(store).map((p) => p.id)).toEqual(['stt-failed']);
    emit(EVENTS.sttError, { stream: 'me', recoverable: true });
    expect(problems(store).map((p) => p.id)).toEqual(['stt-failed']);
    emit(EVENTS.sttSegment, text('system'));
    expect(problems(store).map((p) => p.id)).toEqual(['stt-restarting']);
    emit(EVENTS.sttSegment, { ...text('me'), utt: 2 });
    expect(problems(store)).toEqual([]);
  });
  it('a recovered stream drops its notice without words, a failed one keeps it', () => {
    const { store } = live();
    emit(EVENTS.sttError, { stream: 'me', recoverable: true });
    emit(EVENTS.sttRecovered, { stream: 'me' });
    expect(problems(store)).toEqual([]);
    emit(EVENTS.sttError, { stream: 'me', recoverable: false });
    emit(EVENTS.sttRecovered, { stream: 'me' });
    expect(problems(store).map((p) => p.id)).toEqual(['stt-failed']);
  });
});

describe('UI follow-ups', () => {
  it('says when the call sound is not recorded', () => {
    const { store } = live();
    for (const [issue, key, settings] of [['no_permission', 'overlay.sys.denied', 'permissions'], ['failed', 'overlay.sys.failed', undefined], ['silent', 'overlay.sys.silent', undefined]] as const) {
      emit(EVENTS.sessionState, { phase: 'recording', scenario: 'assist', system_issue: issue });
      expect(problems(store)).toEqual([{ id: 'system-sound', text: ot(key, 'ru'), ...(settings ? { settings } : {}) }]);
    }
    emit(EVENTS.sessionState, { phase: 'recording', scenario: 'assist' });
    expect(problems(store)).toEqual([]);
  });

  const marked = (s: OverlayStore) => render(Answer, { props: { store: s } }).body.includes(ot('overlay.answer.cut', 'ru'));
  it('marks an answer cut by the length limit, failed, or dropped for a new question', () => {
    const s = new OverlayStore();
    s.lang = 'ru';
    answer(s, 'a', 'часть');
    s.applyLlm({ type: 'done', req_id: 'a', truncated: true, usage: null });
    expect(marked(s)).toBe(true);
    answer(s, 'b', 'целиком');
    s.applyLlm({ type: 'done', req_id: 'b', truncated: false, usage: null });
    expect(marked(s)).toBe(false);
    answer(s, 'c', 'часть');
    fail(s, 'c', 'network');
    expect(marked(s)).toBe(true);
    answer(s, 'd', 'часть');
    s.applyLlm({ type: 'start', req_id: 'e', qa_id: 'q' });
    fail(s, 'e', 'api_key_missing');
    expect(s.answer).toBe('часть');
    expect(marked(s)).toBe(true);
  });
  it('does not mark a whole answer when the next question is refused', () => {
    const s = new OverlayStore();
    s.lang = 'ru';
    answer(s, 'a', 'целиком');
    s.applyLlm({ type: 'done', req_id: 'a', truncated: false, usage: null });
    s.applyLlm({ type: 'start', req_id: 'b', qa_id: 'q' });
    fail(s, 'b', 'api_key_missing');
    expect(marked(s)).toBe(false);
  });
});

describe('a new call starts clean', () => {
  const session = (phase: string) => emit(EVENTS.sessionState, { phase, scenario: 'assist' });
  it('drops the notice and the unsent question from before, keeps what comes after it began', () => {
    const { store } = live();
    emit(EVENTS.appNotice, { code: 'no_audio_source' });
    store.draft = 'старый';
    session('starting');
    expect(store.notice).toBeNull();
    expect(store.draft).toBe('');
    emit(EVENTS.appNotice, { code: 'main_closed_unshielded' });
    store.draft = 'новый';
    session('recording');
    session('paused');
    session('recording');
    expect(store.notice).toBe('main_closed_unshielded');
    expect(store.draft).toBe('новый');
  });
  it('ticks the style the hotkeys chose in the core', () => {
    const { store } = live();
    session('recording');
    emit('overlay://template', { id: 'recap' });
    expect(store.templateId).toBe('recap');
  });
});

describe('what stays true', () => {
  it('a returned question does not overwrite one typed meanwhile', async () => {
    const s = new OverlayStore();
    s.draft = 'первый';
    await s.submitDraft(async () => true);
    s.draft = 'второй';
    s.applyLlm({ type: 'start', req_id: 'a', qa_id: 'q' });
    fail(s, 'a', 'api_key_missing');
    expect(s.draft).toBe('второй');
  });
  it('a fatal speech error wins over a recoverable one, whichever came first', () => {
    for (const order of [[false, true], [true, false]]) {
      const s = new OverlayStore();
      s.applySttError({ stream: 'me', recoverable: order[0]! });
      s.applySttError({ stream: 'system', recoverable: order[1]! });
      expect(problems(s).map((p) => p.id)).toEqual(['stt-failed']);
    }
  });
  it('a cut answer claims neither that no file was cited nor that the code is done', () => {
    const body = (truncated: boolean) => {
      const s = new OverlayStore();
      s.lang = 'ru';
      s.applyLlm({ type: 'start', req_id: 'a', qa_id: 'q' });
      s.applyLlm({ type: 'sources', req_id: 'a', sources: [{ kind: 'doc', id: 'd', folder: { kind: 'unsorted' }, title: 'D', at_s: null, page: null, heading_path: [], chunk_id: null, pinned: false, cite: 1 }], withheld: 0, unsearched: false });
      s.applyLlm({ type: 'delta', req_id: 'a', text: '```\nx = 1\n```' });
      s.applyLlm({ type: 'done', req_id: 'a', truncated, usage: null });
      const noFiles = render(Answer, { props: { store: s } }).body.includes('ans-no-files');
      s.codeLine = 5;
      return { noFiles, done: render(Answer, { props: { store: s } }).body.includes(ot('overlay.code.done', 'ru')) };
    };
    expect(body(false)).toEqual({ noFiles: true, done: true });
    expect(body(true)).toEqual({ noFiles: false, done: false });
  });
});
