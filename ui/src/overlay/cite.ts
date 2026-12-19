import { splitBold } from './store.svelte';

export interface AnswerPart {
  text: string;
  bold: boolean;
  cite?: number;
}

const TOKEN = /(`[^`\n]*`)|[ \t]*\[(\d{1,2})\]/g;
const PUNCT = /^[.,;:!?)»…]/;
const BLANKS = /^[ \t]*/;

export function answerParts(text: string, known: (n: number) => boolean, streaming = false): AnswerPart[] {
  const src = streaming ? text.replace(/[ \t]*\[\d{0,2}$/, '') : text;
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
      if (m[1] !== undefined || m.index < last) continue;
      push(m.index);
      last = m.index + m[0].length;
      const lineStart = prev === '' || prev === '\n';
      const blanks = BLANKS.exec(part.text.slice(last))![0].length;
      if (lineStart || PUNCT.test(part.text.slice(last + blanks))) last += blanks;
      const n = Number(m[2]);
      if (known(n)) out.push({ text: '', bold: part.bold, cite: n });
    }
    push(part.text.length);
  }
  return out;
}

export function plainAnswer(text: string): string {
  return answerParts(text, () => false).map((p) => p.text).join('');
}
