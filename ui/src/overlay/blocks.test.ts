import { describe, expect, it } from 'vitest';
import { answerBlocks, blockParts, blockSentences, inlineCode, splitSentences } from './blocks';

const all = () => true;

describe('sentences', () => {
  it('keeps the source number with its sentence and decimals whole', () => {
    expect(splitSentences('Маржа 23,4%. [1] CAC упал до 77 тыс. ₽ за квартал. Итог: рост 2.1 п.п. за год.')).toEqual(['Маржа 23,4%. [1] ', 'CAC упал до 77 тыс. ₽ за квартал. ', 'Итог: рост 2.1 п.п. за год.']);
  });
  it('keeps the [transcript] mark with its sentence', () => {
    expect(splitSentences('Да. [Transcript] Нет [transcript]. Ещё')).toEqual(['Да. [Transcript] ', 'Нет [transcript]. ', 'Ещё']);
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
    expect(b[1]).toEqual({ kind: 'code', lines: [{ n: 0, text: 'def f():' }, { text: '' }, { n: 1, text: '    return 1' }] });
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

const kinds = (text: string, streaming = false) => answerBlocks(text, all, streaming).map((b) => b.kind);
const flat = (text: string, streaming = false) =>
  answerBlocks(text, all, streaming).flatMap((b) => blockParts(b).map((p) => (p.bold ? `<${p.text}>` : p.text)));

describe('nested lists', () => {
  it('keeps the depth of every item and starts again with the next list', () => {
    const b = answerBlocks('- A\n  - B\n      1. C\n  - D\n- E\nтекст\n  - F', all);
    expect(b.flatMap((x) => (x.kind === 'item' ? [x.depth] : []))).toEqual([0, 1, 2, 1, 0, 0]);
  });
});

describe('bold across lines', () => {
  it('stays bold on both lines and shows no stars', () => {
    expect(flat('Это **очень\nважно** сейчас.')).toEqual(['Это ', '<очень>', '<важно>', ' сейчас.']);
    expect(flat('- **начало\nконец** всё')).toEqual(['<начало>', '<конец>', ' всё']);
  });
  it('leaves stars that are never closed, and code, as written', () => {
    expect(flat('2 ** 8\n\nдальше**')).toEqual(['2 ** 8', 'дальше**']);
    expect(flat('`a**b`\nc')).toEqual(['`a**b`', 'c']);
  });
});

describe('tables need their rule row', () => {
  it('reads a table without outer pipes', () => {
    const t = answerBlocks('A | B\n---|--:\n1 | 2\nx | 3\n\nпосле', all)[0]!;
    if (t.kind !== 'table') throw new Error('no table');
    expect(t.head.map((c) => c.text)).toEqual(['A', 'B']);
    expect(t.rows.map((r) => r.map((c) => c.text))).toEqual([['1', '2'], ['x', '3']]);
  });
  it('ends a table without outer pipes before prose that has a pipe of its own', () => {
    const b = answerBlocks('Plan | Price | Seats\n--- | --- | ---\nPro | 10 | 5\nUse `a | b` or x | y here.\nДальше.', all);
    expect(b.map((x) => x.kind)).toEqual(['table', 'text', 'text']);
    expect(b[0]).toMatchObject({ rows: [expect.any(Array)] });
    expect(answerBlocks('Plan | Price | Seats\n--- | --- | ---\nPro | 10', all, true).map((x) => x.kind)).toEqual(['table']);
  });
  it('shows a heading with bold words inside it without stars', () => {
    const b = answerBlocks('## Head **with bold** and more', all);
    expect(blockSentences(b[0]!).map((s) => s.parts.map((p) => p.text).join(''))).toEqual(['Head with bold and more']);
    expect(blockSentences(b[0]!)[0]!.parts.every((p) => p.bold)).toBe(true);
  });
  it('does not carry bold across a blank line', () => {
    const b = answerBlocks('**раз\n\nдва**', all);
    expect(blockParts(b[0]!).concat(blockParts(b[1]!)).some((p) => p.bold)).toBe(false);
  });
  it.each([true, false])('survives thousands of lines after stars that are never closed (streaming %s)', (streaming) => {
    const text = `**начало\n${'строка\n'.repeat(20000)}конец`;
    const started = performance.now();
    expect(answerBlocks(text, all, streaming)).toHaveLength(20002);
    expect(performance.now() - started).toBeLessThan(2000);
  });
  const grid = (text: string) => {
    const b = answerBlocks(text, all);
    return b.map((x) => (x.kind === 'table' ? [x.head, ...x.rows].map((r) => r.map((c) => c.text)) : x.kind));
  };
  it('keeps rows with an empty first or last cell in a table without outer pipes', () => {
    expect(grid('A | B | C\n--|--|--\n1 | 2 |\n | 2 | 3\n4 | 5 | 6')).toEqual([[['A', 'B', 'C'], ['1', '2', ''], ['', '2', '3'], ['4', '5', '6']]]);
    expect(grid(' | Price | Seats\n--|--|--\nPro | 10 | 5')).toEqual([[['', 'Price', 'Seats'], ['Pro', '10', '5']]]);
  });
  it('does not cut a cell at a pipe inside inline code', () => {
    expect(grid('| Команда | Что |\n|---|---|\n| `a|b` | x \\| y |')).toEqual([[['Команда', 'Что'], ['`a|b`', 'x | y']]]);
    expect(grid('Команда | Что\n--|--\n`a \\| b` | c')).toEqual([[['Команда', 'Что'], ['`a | b`', 'c']]]);
  });
  it('leaves piped lines without a rule row as text', () => {
    expect(kinds('| a | b |\n| c | d |')).toEqual(['text', 'text']);
    expect(kinds('a | b\nc | d')).toEqual(['text', 'text']);
    expect(kinds('| a | b |\nпросто текст', true)).toEqual(['text', 'text']);
  });
});

describe('half-streamed input', () => {
  const FULL = 'Итог **по кварталам\nв целом** такой:\n\n- первый\n  - вложенный\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\n```js\nconst a = 1;\n```\n## Дальше\nконец.';
  it('never throws, never shows stars or half a marker, and a block keeps its kind', () => {
    let before: string[] = [];
    for (let n = 1; n <= FULL.length; n++) {
      const part = FULL.slice(0, n);
      const now = kinds(part, true);
      expect(now.slice(0, Math.min(before.length, now.length) - 1), JSON.stringify(part)).toEqual(before.slice(0, Math.min(before.length, now.length) - 1));
      const shown = answerBlocks(part, all, true).flatMap((b) => blockParts(b).map((p) => p.text));
      expect(shown.join('|'), JSON.stringify(part)).not.toMatch(/\*\*|^[-#`|]|\|[-#`|]/);
      before = now;
    }
  });
});
