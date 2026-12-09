import type { SourceRef } from '../lib/ipc/bindings';
import type { Lang } from '../lib/i18n/types';
import { mmss } from '../lib/sourceLabel';
import { ot } from './i18n';

/** Presentation only: preserve retrieval order and the first ref's opening target. */
export function groupSources(sources: readonly SourceRef[], lang: Lang): { ref: SourceRef; label: string }[] {
  const groups = new Map<string, { ref: SourceRef; pages: Set<number>; times: Set<number> }>();
  for (const ref of sources) {
    const key = ref.kind === 'instructions' ? 'instructions' : JSON.stringify([ref.kind, ref.id]);
    let group = groups.get(key);
    if (!group) {
      group = { ref, pages: new Set(), times: new Set() };
      groups.set(key, group);
    }
    if (ref.page !== null) group.pages.add(ref.page);
    if (ref.at_s !== null) group.times.add(ref.at_s);
  }
  const list = (values: string[]) => values.slice(0, 3).join(', ') + (values.length > 3 ? '…' : '');
  return [...groups.values()].map(({ ref, pages, times }) => {
    const n = ref.cite == null ? '' : `${ref.cite} · `;
    if (ref.kind === 'instructions') return { ref, label: n + ot('overlay.src.instructions', lang) };
    const where = pages.size
      ? ot('overlay.src.page', lang, { n: list([...pages].map(String)) })
      : list([...times].map(mmss));
    return { ref, label: n + ref.title + (where ? ` · ${where}` : '') };
  });
}

/**
 * The footer chips of one answer: its own sources plus every cited number that only the call-level map still
 * knows (documents of earlier turns), one chip per document, numbered ones first in number order.
 */
export function answerChips(
  sources: readonly SourceRef[],
  citeRefs: Readonly<Record<number, SourceRef>>,
  cited: readonly number[],
  lang: Lang,
): { ref: SourceRef; label: string }[] {
  const have = new Set(sources.map((s) => s.cite));
  const extra = [...new Set(cited)].filter((n) => !have.has(n) && citeRefs[n]).map((n) => citeRefs[n]!);
  const chips = groupSources([...sources, ...extra], lang);
  const num = (c: { ref: SourceRef }) => c.ref.cite ?? Infinity;
  return chips.map((c, i) => ({ c, i })).sort((a, b) => (num(a.c) === num(b.c) ? a.i - b.i : num(a.c) - num(b.c))).map(({ c }) => c);
}
