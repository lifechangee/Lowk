import { answerParts, type AnswerPart } from './cite';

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
  | { kind: 'item'; sentences: Sentence[]; mark: string; first: boolean; last: boolean }
  | { kind: 'code'; lines: CodeLine[] }
  | { kind: 'table'; head: Cell[]; rows: Cell[][]; right: boolean[] };
export interface Cell {
  text: string;
  parts: AnswerPart[];
}

const ITEM = /^\s*(?:([-*•])|(\d{1,2}[.)]))\s+(.*)$/;
const FENCE = /^\s*```/;
const ROW = /^\s*\|/;
const RULE = /^[\s|:-]*-[\s|:-]*$/;
const NUMBER = /^[−+–~≈-]?\s?[$€£₽]?\d[\d\s.,]*(?:\s?(?:%|п\.\s?п\.|pp|[$€£₽]|млрд|млн|тыс\.?|bn|[kmb]))*$/i;
const NONE = /^[−–—-]?$/;
const BREAK = /[.!?…]["»”)*]*(?:[ \t]*\[\d{1,2}\])*[ \t]+(?=["«“(*`]*[\p{Lu}\d])/gu;

export function splitSentences(line: string): string[] {
  const out: string[] = [];
  let last = 0;
  for (const m of line.matchAll(BREAK)) {
    const end = m.index + m[0].length;
    const s = line.slice(last, end);
    if ((s.split('**').length - 1) % 2 || (s.split('`').length - 1) % 2) continue;
    out.push(s);
    last = end;
  }
  if (last < line.length) out.push(line.slice(last));
  return out;
}

function table(lines: string[], known: (n: number) => boolean): Block | null {
  const cells = lines
    .filter((l, k) => k !== 1 || !RULE.test(l))
    .map((l) =>
      l
        .trim()
        .replace(/\\\|/g, '\u0001')
        .replace(/^\||\|$/g, '')
        .split('|')
        .map((c): Cell => {
          const parts = answerParts(c.replace(/\u0001/g, '|').trim(), known);
          return { text: parts.map((p) => p.text).join('').trim(), parts };
        }),
    );
  const head = cells[0];
  if (!head) return null;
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
  const sentences = (line: string, isLast: boolean): Sentence[] =>
    splitSentences(line).map((s) => ({ i: i++, text: s, parts: answerParts(s, known, streaming && isLast) }));
  let rows: string[] = [];
  lines.forEach((line, k) => {
    if (!code && ROW.test(line)) {
      const open = streaming && k === lines.length - 1;
      if (!open) rows.push(line);
      if (ROW.test(lines[k + 1] ?? '')) return;
      const t = rows.length > 1 || streaming ? table(rows, known) : null;
      const lone = rows.length === 1 && !t;
      rows = [];
      if (t) out.push(t);
      if (!lone) {
        blank = false;
        return;
      }
    }
    if (FENCE.test(line)) {
      if (code) code = null;
      else out.push({ kind: 'code', lines: (code = []) });
      blank = false;
      return;
    }
    if (code) {
      code.push(line.trim() ? { n: n++, text: line } : { text: line });
      return;
    }
    if (!line.trim()) {
      blank = true;
      return;
    }
    const isLast = k === lines.length - 1;
    const item = ITEM.exec(line);
    const prev = out[out.length - 1];
    if (item) {
      const first = prev?.kind !== 'item';
      if (prev?.kind === 'item') prev.last = false;
      out.push({ kind: 'item', mark: item[1] ? '•' : item[2]!, sentences: sentences(item[3]!, isLast), first, last: true });
    } else out.push({ kind: 'text', sentences: sentences(line.replace(/^#{1,4}\s+(.*)$/, '**$1**'), isLast), gap: blank && !!prev });
    blank = false;
  });
  return out;
}

export function inlineCode(text: string): { text: string; code: boolean }[] {
  return text
    .split(/(`[^`\n]+`)/)
    .filter(Boolean)
    .map((t) => (t.length > 2 && t.startsWith('`') && t.endsWith('`') ? { text: t.slice(1, -1), code: true } : { text: t, code: false }));
}
