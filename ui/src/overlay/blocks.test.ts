import { describe, expect, it } from 'vitest';
import { answerBlocks, inlineCode, splitSentences } from './blocks';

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
    expect(b.flatMap((x) => (x.kind === 'code' ? [] : x.sentences.map((s) => s.i)))).toEqual([0, 1, 2, 3, 4, 5]);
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
