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
