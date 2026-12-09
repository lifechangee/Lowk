// «Итоги встречи» (Run result): pure helpers. The model writes Markdown sections (Решения / Задачи / Открытые вопросы);
// an item that came from a «Зафиксировано» excerpt ends with `(зафиксировано 00:12:34)`, a task's deadline sits in
// `(срок: …)`. This file reads that Markdown into items and formats the plain text for Telegram / Slack.

export type MeetingKind = 'decisions' | 'tasks' | 'questions' | 'pinned' | 'other';

export type MeetingItem = {
  /** The bullet without `**`, the pin tag and the deadline tag. */
  text: string;
  /** Tasks: who (when the model named someone). */
  who: string | null;
  /** Tasks: the deadline that was said aloud. */
  due: string | null;
  /** Call time of the «Зафиксировать» press this item reflects. */
  pinnedAt: string | null;
};

export type MeetingSection = { heading: string; kind: MeetingKind; items: MeetingItem[] };

const KINDS: [MeetingKind, RegExp][] = [
  ['decisions', /^(решения|decisions)$/i],
  ['tasks', /^(задачи|tasks|action items)$/i],
  ['questions', /^(открытые вопросы|open questions)$/i],
  ['pinned', /^(зафиксировано|pinned)$/i],
];
const PIN_TAG = /\s*\((?:зафиксировано|pinned)\s+(\d{1,3}:\d{2}:\d{2})\)\s*$/i;
const DUE_TAG = /\s*\((?:срок|due):\s*([^()]+?)\)\s*$/i;
const BULLET = /^\s*(?:[-*]|\d+[.)])\s+(.*)$/;

const plain = (s: string) => s.replace(/\*\*(.+?)\*\*/g, '$1').replace(/\s+/g, ' ').trim();

export function parseItem(raw: string, task: boolean): MeetingItem {
  let rest = raw.trim();
  let pinnedAt: string | null = null;
  const pin = PIN_TAG.exec(rest);
  if (pin) { pinnedAt = pin[1]!; rest = rest.slice(0, pin.index); }
  let due: string | null = null;
  const d = DUE_TAG.exec(rest);
  if (d) { due = d[1]!.trim(); rest = rest.slice(0, d.index); }
  let who: string | null = null;
  if (task) {
    const w = /^\*\*(.+?)(?::\*\*|\*\*:)\s*(.*)$/.exec(rest);
    if (w) { who = plain(w[1]!) || null; rest = w[2]!; }
  }
  return { text: plain(rest), who, due, pinnedAt };
}

/** The `## ` sections of a Run summary; sections without a bullet are dropped. */
export function parseMeeting(md: string | null | undefined): MeetingSection[] {
  const out: MeetingSection[] = [];
  let cur: MeetingSection | null = null;
  for (const line of (md ?? '').split('\n')) {
    const h = /^##\s+(.*)$/.exec(line.trim());
    if (h) {
      const heading = h[1]!.replace(/\*/g, '').trim();
      cur = { heading, kind: KINDS.find(([, re]) => re.test(heading))?.[0] ?? 'other', items: [] };
      out.push(cur);
      continue;
    }
    const b = cur ? BULLET.exec(line) : null;
    if (cur && b) cur.items.push(parseItem(b[1]!, cur.kind === 'tasks'));
  }
  return out.filter((s) => s.items.length > 0);
}

/** `00:12:34` / `12:34` → seconds. */
export function stampSeconds(s: string): number {
  return s.split(':').reduce((n, p) => n * 60 + Number(p), 0);
}

export type MeetingLabels = { title: string };

/**
 * Plain text for a chat (Telegram / Slack): a short heading, section names on their own line, `• ` bullets,
 * tasks as «Кто — что — срок». No Markdown headers and no bold markers; empty sections are omitted.
 */
export function chatText(callTitle: string, date: string, md: string | null | undefined, labels: MeetingLabels): string {
  const lines: string[] = [`${labels.title}: ${callTitle}${date ? `, ${date}` : ''}`];
  for (const s of parseMeeting(md)) {
    lines.push('', s.heading);
    for (const it of s.items) {
      const parts = s.kind === 'tasks' ? [it.who, it.text, it.due] : [it.text];
      lines.push(`• ${parts.filter((p): p is string => !!p).join(' — ')}`);
    }
  }
  return lines.join('\n');
}
