import { dict as ruDict } from './ru';
import { dict as enDict } from './en';

export type Lang = 'ru' | 'en';
export type LangSetting = 'auto' | Lang;
export type Key = keyof typeof ruDict;
export type Params = Record<string, string | number>;
export type PluralCategory = 'one' | 'few' | 'many' | 'other';
export type PluralBase = { [K in Key]: K extends `${infer B}.other` ? B : never }[Key];

export const ru: Record<Key, string> = ruDict;
export const en: Record<Key, string> = enDict;
export const dicts: Record<Lang, Record<string, string>> = { ru, en };

export function resolveLang(setting: LangSetting, systemLocale: string): Lang {
  if (setting !== 'auto') return setting;
  return systemLocale.trim().toLowerCase().startsWith('ru') ? 'ru' : 'en';
}

function format(s: string, params: Params): string {
  return s.replace(/\{(\w+)\}/g, (m, k: string) => (k in params ? String(params[k]) : m));
}

let current: Lang = 'en';
export function setLang(l: Lang): void { current = l; }
export function getLang(): Lang { return current; }

export function t(key: Key, params: Params = {}, lang: Lang = current): string {
  return format(dicts[lang][key] ?? key, params);
}

export function pluralCategory(n: number, lang: Lang = current): PluralCategory {
  return new Intl.PluralRules(lang).select(n) as PluralCategory;
}

export function tPlural(base: PluralBase, n: number, params: Params = {}, lang: Lang = current): string {
  const d = dicts[lang];
  const s = d[`${base}.${pluralCategory(n, lang)}`] ?? d[`${base}.other`] ?? base;
  return format(s, { n, ...params });
}

export function formatNumber(n: number, lang: Lang, options?: Intl.NumberFormatOptions): string {
  return new Intl.NumberFormat(lang, options).format(n);
}
