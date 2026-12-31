import type { RecoveredCall, StuckOutcome } from '../lib/ipc';
import { duration } from './fmt';
import { tm } from './i18n';
import { hrefs } from './router.svelte';

export type RecoveryNotice = { text: string; href: string };

const saved = (s: number): string => (s < 60 ? tm('m.recovered.sec', { n: s }) : duration(s));

export function recoveryNotice(list: RecoveredCall[]): RecoveryNotice | null {
  const last = list[list.length - 1];
  if (!last) return null;
  const title = last.title.trim() || tm('m.recovered.untitled');
  const len = saved(last.duration_s);
  const text = list.length === 1 ? tm('m.recovered.one', { title, len }) : tm('m.recovered.many', { n: list.length, title, len });
  return { text, href: hrefs.call(last.id) };
}

export function stuckNotice(o: StuckOutcome): { text: string; lasting: boolean } & ({ href: string } | { file: string }) {
  if (o.kind === 'failed') return { text: tm('m.stuckFailed'), file: o.file, lasting: true };
  const whole = recoveryNotice([o])!;
  if (!o.partly) return { ...whole, lasting: false };
  return { text: tm('m.stuckPartly', { title: o.title.trim() || tm('m.recovered.untitled'), len: saved(o.duration_s) }), href: whole.href, lasting: true };
}
