export interface AnswerPart {
  text: string;
  bold: boolean;
  cite?: number;
}

export const INLINE_CODE = /(?<!`)(`+)(?!`)[^\n]*?(?<!`)\1(?!`)/g;
const TOKEN = /((?<!`)(`+)(?!`)[^\n]*?(?<!`)\2(?!`))|[ \t]*\[(?:(\d{1,2})|transcript)\]/gi;
const PUNCT = /^[.,;:!?)»…]/;
const BLANKS = /^[ \t]*/;

export function splitBold(s: string): { text: string; bold: boolean }[] {
  const out: { text: string; bold: boolean }[] = [];
  const masked = s.replace(INLINE_CODE, (code) => '_'.repeat(code.length));
  let last = 0;
  for (const m of masked.matchAll(/\*\*(.+?)\*\*/gs)) {
    if (m.index > last) out.push({ text: s.slice(last, m.index), bold: false });
    last = m.index + m[0].length;
    out.push({ text: s.slice(m.index + 2, last - 2), bold: true });
  }
  if (last < s.length) out.push({ text: s.slice(last), bold: false });
  return out;
}

export type Fence = 'text' | 'open' | 'code' | 'close';

function fenceRun(line: string): { mark: string; len: number; tail: string } | null {
  const m = /^(`{3,}|~{3,})(.*)$/s.exec(line);
  return m && { mark: m[1]![0]!, len: m[1]!.length, tail: m[2]! };
}

export function fences(lines: string[]): Fence[] {
  let open: { mark: string; len: number; depth: number } | null = null;
  return lines.map((line) => {
    const quote = /^\s*(?:>\s*)*/.exec(line)![0];
    const depth = quote.split('>').length - 1;
    const rest = line.slice(quote.length);
    if (open && depth >= open.depth) {
      const run = fenceRun(rest);
      if (depth !== open.depth || !run || run.mark !== open.mark || run.len < open.len || run.tail.trim()) return 'code';
      open = null;
      return 'close';
    }
    const run = fenceRun(rest.replace(/^(?:\d+[.)]|[-*+•])[ \t]\s*/, ''));
    open = run && (run.mark === '~' || !run.tail.includes('`')) ? { mark: run.mark, len: run.len, depth } : null;
    return open ? 'open' : 'text';
  });
}

function runs(text: string): { code: boolean; text: string }[] {
  const lines = text.split('\n');
  const marks = fences(lines);
  const out: { code: boolean; text: string }[] = [];
  lines.forEach((line, i) => {
    const code = marks[i] !== 'text';
    const last = out[out.length - 1];
    if (last?.code === code) last.text += `\n${line}`;
    else out.push({ code, text: line });
  });
  return out;
}

export function boldSegments(text: string): { text: string; bold: boolean }[] {
  return runs(text).flatMap((r, i) => {
    const parts = r.code ? [{ text: r.text, bold: false }] : answerParts(r.text, () => false);
    return i ? [{ text: '\n', bold: false }, ...parts] : parts;
  });
}

export function answerParts(text: string, known: (n: number) => boolean, streaming = false): AnswerPart[] {
  const src = streaming ? text.replace(/[ \t]*\[(\d{0,2}|[a-z]+)$/i, (tail, inner: string) => (/^\d*$/.test(inner) || 'transcript'.startsWith(inner.toLowerCase()) ? '' : tail)) : text;
  const out: AnswerPart[] = [];
  let prev = '';
  for (const part of splitBold(src)) {
    let last = 0;
    const push = (to: number) => {
      if (to <= last) return;
      const t = part.text.slice(last, to);
      out.push({ text: t, bold: part.bold });
      prev = t[t.length - 1]!;
    };
    for (const m of part.text.matchAll(TOKEN)) {
      if (m[1] !== undefined || m.index + m[0].length <= last) continue;
      push(m.index);
      last = m.index + m[0].length;
      const lineStart = prev === '' || prev === '\n';
      const blanks = BLANKS.exec(part.text.slice(last))![0].length;
      if (lineStart || PUNCT.test(part.text.slice(last + blanks))) last += blanks;
      const n = Number(m[3]);
      if (known(n)) out.push({ text: '', bold: part.bold, cite: n });
    }
    push(part.text.length);
  }
  return out;
}

export function plainAnswer(text: string): string {
  return runs(text)
    .map((r) => (r.code ? r.text : answerParts(r.text, () => false).map((p) => p.text).join('')))
    .join('\n');
}
