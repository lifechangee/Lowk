import { t } from '../lib/i18n/locale.svelte';
import type { Key, Params } from '../lib/i18n';

export type MKey = Key;

export function tm(key: Key, params: Params = {}): string {
  return t(key, params);
}
