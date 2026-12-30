import { answerParts, fences, INLINE_CODE, type AnswerPart } from './cite';

export interface Sentence {
  i: number;
  text: string;
  parts: AnswerPart[];
}
export interface CodeLine {
  n?: number;
  text: string;
}
export type Block =
  | { kind: 'text'; sentences: Sentence[]; gap: boolean }
  | { kind: 'item'; sentences: Sentence[]; mark: string; depth: number; first: boolean; last: boolean }
  | { kind: 'code'; lines: CodeLine[] }
  | { kind: 'table'; head: Cell[]; rows: Cell[][]; right: boolean[] };
export interface Cell {
  text: string;
  parts: AnswerPart[];
}

const ITEM = /^(\s*)(?:([-*•])|(\d{1,2}[.)]))\s+(.*)$/;
const ROW = /^\s*\|/;
const RULE = /^(?=.*\|)[\s|:-]*-[\s|:-]*$/;
const RULE_START = /^[\s|:-]*$/;
const PARTIAL = /^\s*(?:[-*•]|\d{1,2}[.)]?|#{1,4}|`{1,2}|\*{1,2})\s*$/;
const NUMBER = /^[−+–~≈-]?\s?[$€£₽]?\d[\d\s.,]*(?:\s?(?:%|п\.\s?п\.|pp|[$€£₽]|млрд|млн|тыс\.?|bn|[kmb]))*$/i;
const NONE = /^[−–—-]?$/;
const BREAK = /[.!?…]["»”)*]*(?:[ \t]*\[(?:\d{1,2}|[Tt][Rr][Aa][Nn][Ss][Cc][Rr][Ii][Pp][Tt])\])*[ \t]+(?=["«“(*`]*[\p{Lu}\d])/gu;

export function splitSentences(line: string): string[] {
  const out: string[] = [];
  let last = 0;
  for (const m of line.matchAll(BREAK)) {
    const end = m.index + m[0].length;
    const s = line.slice(last, end);
    if (stars(s) % 2 || (s.split('`').length - 1) % 2) continue;
    out.push(s);
    last = end;
  }
  if (last < line.length) out.push(line.slice(last));
  return out;
}

function cellsOf(line: string, columns: number, outer: boolean): string[] {
  const text = line.trim();
  const cells = text
    .replace(/(`[^`]*`)|\\\||\|/g, (m, code?: string) => (code ? code.replace(/\\?\|/g, '\u0001') : m === '|' ? '\u0002' : '\u0001'))
    .split('\u0002')
    .map((c) => c.replaceAll('\u0001', '|').trim());
  if (text.startsWith('|') && (outer || cells.length > columns)) cells.shift();
  if (text.endsWith('|') && !text.endsWith('\\|') && (outer || cells.length > columns)) cells.pop();
  return cells;
}

const stars = (line: string) => line.replace(INLINE_CODE, '').split('**').length - 1;

function table(lines: string[], columns: number, outer: boolean, known: (n: number) => boolean): Block {
  const cells = lines.map((l) =>
    cellsOf(l, columns, outer).map((c): Cell => {
      const parts = answerParts(c, known);
      return { text: parts.map((p) => p.text).join('').trim(), parts };
    }),
  );
  const head = cells[0]!;
  const rows = cells.slice(1).map((r) => head.map((_, i) => r[i] ?? { text: '', parts: [] }));
  const right = head.map((_, i) => i > 0 && rows.some((r) => NUMBER.test(r[i]!.text)) && rows.every((r) => NUMBER.test(r[i]!.text) || NONE.test(r[i]!.text)));
  return { kind: 'table', head, rows, right };
}

export const blockSentences = (b: Block): Sentence[] => (b.kind === 'text' || b.kind === 'item' ? b.sentences : []);
export const blockParts = (b: Block): AnswerPart[] =>
  b.kind === 'table' ? [b.head, ...b.rows].flatMap((r) => r.flatMap((c) => c.parts)) : blockSentences(b).flatMap((s) => s.parts);

export function answerBlocks(text: string, known: (n: number) => boolean, streaming = false): Block[] {
  const out: Block[] = [];
  let code: CodeLine[] | null = null;
  let n = 0;
  let i = 0;
  let blank = false;
  const lines = text.trim().split('\n');
  const marks = fences(lines);
  const sentences = (line: string, isLast: boolean): Sentence[] =>
    splitSentences(line).map((s) => ({ i: i++, text: s, parts: answerParts(s, known, streaming && isLast) }));
  const ends = (l: string, k: number) => !l.trim() || marks[k] !== 'text' || ROW.test(l) || ITEM.test(l);
  const closes = (k: number): boolean => {
    for (let j = k + 1; j <= k + 50; j++) {
      const next = lines[j];
      if (next === undefined) return streaming;
      if (ends(next, j)) break;
      if (stars(next) % 2) return true;
    }
    return false;
  };
  let bold = false;
  const balanced = (body: string, k: number): string => {
    let full = !bold ? body : body.startsWith('**') ? body.slice(2) : `**${body}`;
    bold = false;
    if (streaming && k === lines.length - 1 && stars(full) % 2) full = full.replace(/\*{1,2}$/, '');
    if (stars(full) % 2 && closes(k)) {
      full += '**';
      bold = true;
    }
    return full;
  };
  let indents: number[] = [];
  for (let k = 0; k < lines.length; k++) {
    const line = lines[k]!;
    const isLast = k === lines.length - 1;
    const fence = marks[k]!;
    if (fence === 'code') {
      code!.push(line.trim() ? { n: n++, text: line } : { text: line });
      continue;
    }
    code = null;
    if (fence !== 'text') {
      if (fence === 'open') out.push({ kind: 'code', lines: (code = []) });
      blank = false;
      continue;
    }
    if (!line.trim()) {
      blank = true;
      continue;
    }
    const outer = ROW.test(line);
    const next = lines[k + 1];
    if (line.includes('|') && RULE.test(next ?? '')) {
      let end = k + 2;
      const piped = ROW.test(next!);
      const columns = cellsOf(line, cellsOf(next!, 0, true).length, piped).length;
      const row = (l: string, k: number) => {
        if (piped) return ROW.test(l);
        const n = l.includes('|') ? cellsOf(l, columns, false).length : 0;
        return n === columns || (streaming && k === lines.length - 1 && n > 0 && n < columns);
      };
      while (end < lines.length && row(lines[end]!, end)) end++;
      const written = streaming && end === lines.length ? end - 1 : end;
      out.push(table([line, ...lines.slice(k + 2, Math.max(k + 2, written))], columns, piped, known));
      k = end - 1;
      blank = false;
      continue;
    }
    if (streaming && ((outer && (isLast || (k === lines.length - 2 && RULE_START.test(next!)))) || (isLast && PARTIAL.test(line)))) break;
    const item = ITEM.exec(line);
    const prev = out[out.length - 1];
    if (item) {
      const first = prev?.kind !== 'item';
      const indent = item[1]!.replace(/\t/g, '    ').length;
      if (first) indents = [indent];
      while (indents.length > 1 && indent < indents[indents.length - 1]!) indents.pop();
      if (indent >= indents[indents.length - 1]! + 2) indents.push(indent);
      if (prev?.kind === 'item') prev.last = false;
      out.push({ kind: 'item', mark: item[2] ? '•' : item[3]!, depth: indents.length - 1, sentences: sentences(balanced(item[4]!, k), isLast), first, last: true });
    } else out.push({ kind: 'text', sentences: sentences(balanced(line.replace(/^#{1,4}\s+(.*)$/, (_, head: string) => `**${head.replace(/(`[^`]*`)|\*\*/g, '$1')}**`), k), isLast), gap: blank && !!prev });
    blank = false;
  }
  return out;
}

export function inlineCode(text: string): { text: string; code: boolean }[] {
  const out: { text: string; code: boolean }[] = [];
  let last = 0;
  for (const m of text.matchAll(INLINE_CODE)) {
    const n = m[1]!.length;
    if (m[0].length <= 2 * n) continue;
    if (m.index > last) out.push({ text: text.slice(last, m.index), code: false });
    out.push({ text: m[0].slice(n, -n), code: true });
    last = m.index + m[0].length;
  }
  if (last < text.length) out.push({ text: text.slice(last), code: false });
  return out;
}
