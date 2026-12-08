import { splitBold } from './store.svelte';

/** A piece of an answer: plain/bold text, or a citation marker (`cite` = the document number, `text` empty). */
export interface AnswerPart {
  text: string;
  bold: boolean;
  cite?: number;
}

// A backtick span is left alone; a marker is `[` 1-2 digits `]` with the blanks before it, so «текст [1].» becomes «текст¹.».
const TOKEN = /(`[^`\n]*`)|[ \t]*\[(\d{1,2})\]/g;
const PUNCT = /^[.,;:!?)»…]/;
const BLANKS = /^[ \t]*/;

/**
 * Splits an answer into bold / plain text and citation markers. A marker whose number `known` rejects is dropped
 * (the model may invent one); a `[1` still being streamed is hidden until it closes. The blanks around a marker
 * go too: before it always, after it when it starts a line or punctuation follows.
 */
export function answerParts(text: string, known: (n: number) => boolean, streaming = false): AnswerPart[] {
  const src = streaming ? text.replace(/[ \t]*\[\d{0,2}$/, '') : text;
  const out: AnswerPart[] = [];
  let prev = ''; // the last character of the text emitted so far ('' = nothing yet)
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

/** The answer as plain text for the clipboard: no bold marks, no citation markers. */
export function plainAnswer(text: string): string {
  return answerParts(text, () => false).map((p) => p.text).join('');
}
