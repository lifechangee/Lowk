import { describe, expect, it } from 'vitest';
import type { SourceRef } from '../lib/ipc/bindings';
import { answerParts, plainAnswer } from './cite';
import { OverlayStore } from './store.svelte';
import { answerChips, groupSources } from './source-groups';

const ref = (cite: number | null, extra: Partial<SourceRef> = {}): SourceRef => ({
  kind: 'doc', id: `doc-${cite}`, folder: { kind: 'unsorted' }, title: `Doc ${cite}`,
  at_s: null, page: null, heading_path: [], chunk_id: null, pinned: false, cite, ...extra,
});
const known = (...ns: number[]) => (n: number) => ns.includes(n);
const shape = (s: string, k: (n: number) => boolean, streaming = false) =>
  answerParts(s, k, streaming).map((p) => (p.cite !== undefined ? `[${p.cite}]` : p.bold ? `**${p.text}**` : p.text));

describe('citation markers', () => {
  it('renders known numbers as markers and attaches them to the word before', () => {
    expect(shape('Ставка 5% [2]. Дальше [1][3].', known(1, 2, 3))).toEqual(['Ставка 5%', '[2]', '. Дальше', '[1]', '[3]', '.']);
  });
  it('drops unknown numbers together with their blanks', () => {
    expect(shape('a [9] b [2] c', known(2))).toEqual(['a', ' b', '[2]', ' c']);
    expect(shape('Тут [7].', known())).toEqual(['Тут', '.']);
  });
  it('works next to and inside bold', () => {
    expect(shape('**Маржа 23%** [1] выросла', known(1))).toEqual(['**Маржа 23%**', '[1]', ' выросла']);
    expect(shape('**Маржа [1]** тут', known(1))).toEqual(['**Маржа**', '[1]', ' тут']);
  });
  it('leaves non-digit, empty, long and code brackets alone', () => {
    const s = 'a [x] b [] c [123] d `v[1]` e [1a]';
    expect(shape(s, known(1, 123)).join('')).toBe(s);
  });
  it('eats the blanks after a marker before punctuation and at line start, keeps one before a word', () => {
    expect(shape('до квартала [1] [3] , а про', known(1, 3))).toEqual(['до квартала', '[1]', '[3]', ', а про']);
    expect(shape('конец [2] .', known(2))).toEqual(['конец', '[2]', '.']);
    expect(shape('x [2] слово', known(2))).toEqual(['x', '[2]', ' слово']);
    expect(shape('a\n[1] b', known(1))).toEqual(['a\n', '[1]', 'b']);
    expect(shape('[1]   b', known(1))).toEqual(['[1]', 'b']);
    expect(plainAnswer('до квартала [1] [3] , а')).toBe('до квартала, а');
  });
  it('hides a half-received marker while streaming and shows plain text when not', () => {
    for (const tail of ['[', '[1', '[12', ' [1']) expect(shape(`Ответ${tail}`, known(1, 12), true).join('')).toBe('Ответ');
    expect(shape('Ответ [1', known(1), false).join('')).toBe('Ответ [1');
    expect(shape('Ответ [1]', known(1), true)).toEqual(['Ответ', '[1]']);
    expect(shape('Ответ [123', known(1), true).join('')).toBe('Ответ [123');
  });
  it('removes the [transcript] mark in any case, but not in code or other brackets', () => {
    expect(shape('Да [transcript]. И [Transcript] тут [TRANSCRIPT]', known(1))).toEqual(['Да', '. И', ' тут']);
    expect(plainAnswer('[transcript] Начало `a[transcript]`\n```\nb[transcript]\n```')).toBe('Начало `a[transcript]`\n```\nb[transcript]\n```');
    expect(plainAnswer('[transcripts] и [script]')).toBe('[transcripts] и [script]');
  });
  it('hides a half-received [transcript] while streaming only while it can still be the mark', () => {
    for (const tail of ['[t', ' [transcr', ' [Transcript']) expect(shape(`Ответ${tail}`, known(), true).join('')).toBe('Ответ');
    for (const tail of [' [te', ' [transcripts']) expect(shape(`Ответ${tail}`, known(), true).join('')).toBe(`Ответ${tail}`);
  });
  it('copies plain text without markers, bold marks or double spaces', () => {
    expect(plainAnswer('Ставка **5%** [2]. А ещё [1] [3] важно [9].')).toBe('Ставка 5%. А ещё важно.');
    expect(plainAnswer('Строка [1]\n[2] другая')).toBe('Строка\nдругая');
    expect(plainAnswer('[1] Начало')).toBe('Начало');
    expect(plainAnswer('`x[1]` без изменений')).toBe('`x[1]` без изменений');
  });
});

describe('numbered source chips', () => {
  it('prefixes the number, groups by document and leaves numberless chips as before', () => {
    const groups = groupSources([ref(1, { kind: 'instructions', id: 'f' }), ref(2, { page: 3, chunk_id: 'a' }), ref(2, { id: 'doc-2', page: 5, chunk_id: 'b' }), ref(null, { id: 'old' })], 'ru');
    expect(groups.map((g) => g.label)).toEqual(['1 · Инструкции папки', '2 · Doc 2, стр. 3, 5', 'Doc null']);
  });
});

describe('answer footer chips', () => {
  const map = { 1: ref(1, { kind: 'instructions', id: 'f' }), 2: ref(2, { page: 3 }), 3: ref(3) };
  it('adds cited documents of earlier turns, once, in number order', () => {
    const own = [ref(3)];
    const chips = answerChips(own, map, [1, 3, 1, 9], 'ru');
    expect(chips.map((c) => c.label)).toEqual(['1 · Инструкции папки', '3 · Doc 3']);
    expect(answerChips(own, map, [3], 'ru').map((c) => c.label)).toEqual(['3 · Doc 3']);
    expect(answerChips([], map, [2, 1], 'ru').map((c) => c.label)).toEqual(['1 · Инструкции папки', '2 · Doc 2, стр. 3']);
  });
  it('keeps numberless chips as they were, after numbered ones', () => {
    expect(answerChips([ref(null, { id: 'old' }), ref(2)], map, [], 'ru').map((c) => c.label)).toEqual(['2 · Doc 2', 'Doc null']);
  });
});

describe('call-level citation map', () => {
  const turn = (s: OverlayStore, req: string, refs: SourceRef[]) => {
    s.applyLlm({ type: 'start', req_id: req, qa_id: `q-${req}` });
    s.applyLlm({ type: 'sources', req_id: req, sources: refs, withheld: 0, unsearched: false });
    s.applyLlm({ type: 'done', req_id: req, truncated: false, usage: null });
  };
  it('survives the next answer, picks up new documents and resets with the call', () => {
    const s = new OverlayStore();
    turn(s, 'a', [ref(1), ref(2)]);
    turn(s, 'b', [ref(3)]);
    expect(s.sources.map((x) => x.cite)).toEqual([3]);
    expect(Object.keys(s.citeRefs)).toEqual(['1', '2', '3']);
    expect(s.citeRefs[1]!.title).toBe('Doc 1');
    turn(s, 'c', []);
    expect(s.citeRefs[2]!.title).toBe('Doc 2');
    s.reset();
    expect(s.citeRefs).toEqual({});
  });
  it('ignores sources without a number (old data)', () => {
    const s = new OverlayStore();
    turn(s, 'a', [ref(null)]);
    expect(s.citeRefs).toEqual({});
  });
});
