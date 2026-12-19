// Main-window string layer: every key lives in `lib/i18n` (`m.*` namespace plus the shared ones).
import { t } from '../lib/i18n/locale.svelte';
import type { Key, Params } from '../lib/i18n';

export type MKey = Key;

/** Translate a key; reactive in templates (reads the current locale). */
export function tm(key: Key, params: Params = {}): string {
  return t(key, params);
}
