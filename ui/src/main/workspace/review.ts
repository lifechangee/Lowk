// «Разбор вопросов» (Assist result): pure helpers. The question list comes from the saved Q&A, never from the model;
// the summary only supplies the main points.
import type { QaOrigin } from '../../lib/ipc';

export type ReviewQa = {
  at_s: number;
  question: string;
  answer: string;
  my_answer: string | null;
  my_answer_at_s: number | null;
  origin?: QaOrigin | null;
};

/** A section the app builds itself (the model's list of questions, old summaries included). */
const QUESTIONS_HEADING = /^(вопросы ко мне|questions to me)/i;

/** The summary without its «Вопросы ко мне» / «Questions to me» section: the cards show the questions. */
export function pointsMarkdown(md: string | null | undefined): string {
  if (!md) return '';
  const out: string[] = [];
  let keep = true;
  for (const line of md.split('\n')) {
    const h = /^##\s+(.*)$/.exec(line.trim());
    if (h) keep = !QUESTIONS_HEADING.test(h[1]!.replace(/\*/g, '').trim());
    if (keep) out.push(line);
  }
  return out.join('\n').trim();
}

/** `**bold**` segments of a model answer. */
export const boldParts = (s: string): { b: boolean; t: string }[] =>
  s.split(/\*\*(.+?)\*\*/g).map((t, i) => ({ b: i % 2 === 1, t })).filter((x) => x.t);

const plain = (s: string) => s.replace(/\*\*(.+?)\*\*/g, '$1').trim();

export type ReviewLabels = {
  title: string;
  points: string;
  questions: string;
  hint: string;
  myAnswer: string;
  noAnswer: string;
  origin: (o: QaOrigin) => string;
};

/** The whole review as plain text: main points, then every question with the hint and «Мой ответ», in call order. */
export function reviewText(
  callTitle: string,
  summaryMd: string | null | undefined,
  qa: ReviewQa[],
  labels: ReviewLabels,
  clock: (s: number) => string,
): string {
  const lines: string[] = [`${labels.title}: ${callTitle}`];
  const points = pointsMarkdown(summaryMd)
    .split('\n')
    .map((l) => l.trim())
    .filter((l) => l && !l.startsWith('##'));
  if (points.length) lines.push('', labels.points, ...points.map((l) => (/^([-*]|\d+[.)])\s/.test(l) ? `- ${plain(l.replace(/^([-*]|\d+[.)])\s+/, ''))}` : plain(l))));
  if (qa.length) {
    lines.push('', labels.questions);
    qa.forEach((q, i) => {
      const origin = q.origin ? ` · ${labels.origin(q.origin)}` : '';
      lines.push('', `${i + 1}. [${clock(q.at_s)}${origin}] ${q.question.trim()}`);
      lines.push(`   ${labels.hint}: ${plain(q.answer).replace(/\n+/g, ' ')}`);
      const mine = q.my_answer?.trim();
      lines.push(`   ${labels.myAnswer}${mine && q.my_answer_at_s !== null ? ` [${clock(q.my_answer_at_s)}]` : ''}: ${mine || labels.noAnswer}`);
    });
  }
  return lines.join('\n');
}
