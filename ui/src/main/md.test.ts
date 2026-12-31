import { describe, expect, it } from 'vitest';
import { blocks } from './md';

describe('J5 a line with | that is not a table', () => {
  it('stays visible as text', () => {
    const text = (md: string) => blocks(md).map((b) => (b.k === 'p' ? b.text.map((t) => t.t).join('') : b.k));
    expect(text('before\n\n| a | b\n\nafter')).toEqual(['before', '| a | b', 'after']);
    expect(text('| one |\n| two |')).toEqual(['| one |', '| two |']);
    expect(text('|x| is the absolute value')).toEqual(['|x| is the absolute value']);
  });
});

describe('code under a list item', () => {
  it('is a code block that keeps the indentation inside its fence', () => {
    const got = blocks('1. Step:\n   ```py\n   def f():\n       return 1\n   ```\nDone');
    expect(got[1]).toEqual({ k: 'code', text: 'def f():\n    return 1' });
    expect(got.map((b) => b.k)).toEqual(['ol', 'code', 'p']);
  });
});

describe('fences', () => {
  const kinds = (md: string) => blocks(md).map((b) => b.k);
  it('a backtick run with a backtick after it is inline code, not a fence', () => {
    expect(kinds('- files:\n  ```ls``` lists files\n\nDone')).toEqual(['ul', 'p', 'p']);
    expect(kinds('```ls``` lists files\n\nDone')).toEqual(['p', 'p']);
  });
  it('closes only with the same mark, at least as long, and nothing after it', () => {
    for (const [open, inside] of [['~~~py', '```'], ['````md', '```'], ['```', '~~~'], ['```', '``` not yet']] as const) {
      const mark = /^(`+|~+)/.exec(open)![0];
      expect(blocks(`${open}\n${inside}\nx\n${mark}\nDone`)).toEqual([
        { k: 'code', text: `${inside}\nx` },
        { k: 'p', text: [{ t: 'Done' }] },
      ]);
    }
  });
});

describe('a line that is only an HTML comment', () => {
  it('is hidden in documents and shown in answers', () => {
    const md = 'Put this:\n\n<!-- note -->';
    expect(blocks(md)).toHaveLength(1);
    expect(blocks(md, true).at(-1)).toEqual({ k: 'p', text: [{ t: '<!-- note -->' }] });
  });
});

describe('a fence on the list line itself', () => {
  it('closes at the indented closer and leaves the rest of the answer', () => {
    for (const mark of ['- ', '1. ']) {
      const pad = ' '.repeat(mark.length);
      expect(blocks(`- a\n${mark}\`\`\`py\n${pad}def f():\n${pad}    pass\n${pad}\`\`\`\nDone`).slice(1)).toEqual([
        { k: 'code', text: 'def f():\n    pass' },
        { k: 'p', text: [{ t: 'Done' }] },
      ]);
    }
  });
});
