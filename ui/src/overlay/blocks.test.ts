import { describe, expect, it } from 'vitest';
import { answerBlocks, blockParts, blockSentences, inlineCode, splitSentences } from './blocks';

const all = () => true;

describe('sentences', () => {
  it('keeps the source number with its sentence and decimals whole', () => {
    expect(splitSentences('Маржа 23,4%. [1] CAC упал до 77 тыс. ₽ за квартал. Итог: рост 2.1 п.п. за год.')).toEqual(['Маржа 23,4%. [1] ', 'CAC упал до 77 тыс. ₽ за квартал. ', 'Итог: рост 2.1 п.п. за год.']);
  });
  it('never cuts inside bold or inline code', () => {
    expect(splitSentences('**Раз. Два.** Три')).toEqual(['**Раз. Два.** ', 'Три']);
    expect(splitSentences('Возьмите `a. B` здесь')).toHaveLength(1);
  });
});

describe('blocks', () => {
  it('turns list markers into items and numbers sentences through the whole answer', () => {
    const b = answerBlocks('Главное:\n- Маржа выросла. Это много.\n- CAC упал.\n1. Первый\n\nКонец.', all);
    expect(b.map((x) => x.kind)).toEqual(['text', 'item', 'item', 'item', 'text']);
    expect(b.flatMap((x) => blockSentences(x).map((s) => s.i))).toEqual([0, 1, 2, 3, 4, 5]);
    expect(b[1]).toMatchObject({ mark: '•', first: true, last: false });
    expect(b[3]).toMatchObject({ mark: '1.', first: false, last: true });
    expect(b[4]).toMatchObject({ gap: true });
  });
  it('keeps indents, numbers only lines with text and survives an unfinished fence', () => {
    const b = answerBlocks('Скажу так.\n```py\ndef f():\n\n    return 1\n```\nДальше\n```\nx = 2', all, true);
    expect(b.map((x) => x.kind)).toEqual(['text', 'code', 'text', 'code']);
    expect(b[1]).toEqual({ kind: 'code', lines: [{ n: 0, text: 'def f():' }, { n: -1, text: '' }, { n: 1, text: '    return 1' }] });
    expect(b[3]).toEqual({ kind: 'code', lines: [{ n: 2, text: 'x = 2' }] });
  });
  it('shows headings as bold and finds inline code', () => {
    expect(answerBlocks('## Итог', all)[0]).toMatchObject({ sentences: [{ parts: [{ text: 'Итог', bold: true }] }] });
    expect(inlineCode('верни `null` тут')).toEqual([{ text: 'верни ', code: false }, { text: 'null', code: true }, { text: ' тут', code: false }]);
  });
});

describe('tables', () => {
  const T = 'По кварталам:\n| | 2 кв. | 3 кв. |\n|---|---:|---|\n| Выручка, млн ₽ | 349 | 412 [1] |\n| Маржа | 21,3% | — |\nДальше.';
  it('reads the header, the rows and which columns are numbers', () => {
    const b = answerBlocks(T, all);
    expect(b.map((x) => x.kind)).toEqual(['text', 'table', 'text']);
    const t = b[1]!;
    if (t.kind !== 'table') throw new Error('no table');
    expect(t.head.map((c) => c.text)).toEqual(['', '2 кв.', '3 кв.']);
    expect(t.rows.map((r) => r.map((c) => c.text))).toEqual([['Выручка, млн ₽', '349', '412'], ['Маржа', '21,3%', '—']]);
    expect(t.right).toEqual([false, true, true]);
    expect(blockParts(t).some((p) => p.cite === 1)).toBe(true);
    expect(b.flatMap(blockSentences).map((x) => x.text)).toEqual(['По кварталам:', 'Дальше.']);
  });
  it('shows a row only when it is written whole', () => {
    const rows = (text: string) => answerBlocks(text, all, true).flatMap((b) => (b.kind === 'table' ? [b.rows.length] : []));
    expect(rows('| A | B |')).toEqual([]);
    expect(rows('| A | B |\n|--')).toEqual([0]);
    expect(rows('| A | B |\n|---|---|\n| 1 | 2')).toEqual([0]);
    expect(rows('| A | B |\n|---|---|\n| 1 | 2 |\n')).toEqual([0]);
    expect(rows('| A | B |\n|---|---|\n| 1 | 2 |\n| 3')).toEqual([1]);
  });
  it('leaves pipes in text and code alone and fills short rows', () => {
    expect(answerBlocks('a | b', all).map((b) => b.kind)).toEqual(['text']);
    expect(answerBlocks('| одна строка', all).map((b) => b.kind)).toEqual(['text']);
    expect(answerBlocks('```\n| x |\n| y |\n```', all).map((b) => b.kind)).toEqual(['code']);
    const t = answerBlocks('| A | B |\n|---|---|\n| a \\| b |', all)[0]!;
    expect(t.kind === 'table' && t.rows[0]!.map((c) => c.text)).toEqual(['a | b', '']);
  });
});
