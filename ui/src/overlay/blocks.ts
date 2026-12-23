import { answerParts, type AnswerPart } from './cite';

export interface Sentence {
  i: number;
  text: string;
  parts: AnswerPart[];
}
export interface CodeLine {
  n: number;
  text: string;
}
export type Block =
  | { kind: 'text'; sentences: Sentence[]; gap: boolean }
  | { kind: 'item'; sentences: Sentence[]; mark: string; first: boolean; last: boolean }
  | { kind: 'code'; lines: CodeLine[] };

const ITEM = /^\s*(?:([-*•])|(\d{1,2}[.)]))\s+(.*)$/;
const FENCE = /^\s*```/;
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

export function answerBlocks(text: string, known: (n: number) => boolean, streaming = false): Block[] {
  const out: Block[] = [];
  let code: CodeLine[] | null = null;
  let n = 0;
  let i = 0;
  let blank = false;
  const lines = text.trim().split('\n');
  const sentences = (line: string, isLast: boolean): Sentence[] =>
    splitSentences(line).map((s) => ({ i: i++, text: s, parts: answerParts(s, known, streaming && isLast) }));
  lines.forEach((line, k) => {
    if (FENCE.test(line)) {
      if (code) code = null;
      else out.push({ kind: 'code', lines: (code = []) });
      blank = false;
      return;
    }
    if (code) {
      code.push({ n: line.trim() ? n++ : -1, text: line });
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
