import { describe, expect, it } from 'vitest';
import { boldParts, reviewText } from '../main/workspace/review';
import { answerBlocks, inlineCode } from './blocks';
import { plainAnswer } from './cite';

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
  });
});
