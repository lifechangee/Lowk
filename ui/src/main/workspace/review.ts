import type { QaOrigin } from '../../lib/ipc';
import { boldSegments, fences, plainAnswer } from '../../overlay/cite';

export type ReviewQa = {
  at_s: number;
  question: string;
  answer: string;
  my_answer: string | null;
  my_answer_at_s: number | null;
  origin?: QaOrigin | null;
};

const QUESTIONS_HEADING = /^(вопросы ко мне|questions to me)/i;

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

export const boldParts = (s: string): { b: boolean; t: string }[] =>
  boldSegments(s).map((p) => ({ b: p.bold, t: p.text }));

const plain = (s: string) => plainAnswer(s).trim();
const hasCode = (s: string) => fences(s.split('\n')).includes('open');

export type ReviewLabels = {
  title: string;
  points: string;
  questions: string;
  hint: string;
  myAnswer: string;
  noAnswer: string;
  origin: (o: QaOrigin) => string;
};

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
      const hint = plain(q.answer);
      lines.push(hasCode(hint) ? `   ${labels.hint}:\n${hint}` : `   ${labels.hint}: ${hint.replace(/\n+/g, ' ')}`);
      const mine = q.my_answer?.trim();
      lines.push(`   ${labels.myAnswer}${mine && q.my_answer_at_s !== null ? ` [${clock(q.my_answer_at_s)}]` : ''}: ${mine || labels.noAnswer}`);
    });
  }
  return lines.join('\n');
}
