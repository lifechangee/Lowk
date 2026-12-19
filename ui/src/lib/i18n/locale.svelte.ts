import { commands } from '../ipc';
import {
  formatNumber,
  pluralCategory,
  resolveLang,
  setLang,
  t as translate,
  tPlural as translatePlural,
  type Key,
  type Lang,
  type LangSetting,
  type Params,
  type PluralBase,
} from './index';

class Locale {
  setting = $state<LangSetting>('auto');
  systemLocale = $state('en');
  lang: Lang = $derived(resolveLang(this.setting, this.systemLocale));

  init(systemLocale: string, setting: LangSetting = 'auto'): void {
    this.systemLocale = systemLocale;
    this.setting = setting;
    this.#syncDocument();
  }

  setSetting(setting: LangSetting): void {
    this.setting = setting;
    this.#syncDocument();
  }

  setSystemLocale(systemLocale: string): void {
    this.systemLocale = systemLocale;
    this.#syncDocument();
  }

  t = (key: Key, params?: Params): string => translate(key, params, this.lang);

  tPlural = (base: PluralBase, n: number, params?: Params): string =>
    translatePlural(base, n, params, this.lang);

  plural = (n: number) => pluralCategory(n, this.lang);

  number = (n: number, options?: Intl.NumberFormatOptions): string =>
    formatNumber(n, this.lang, options);

  #syncDocument(): void {
    setLang(this.lang);
    if (typeof document !== 'undefined') document.documentElement.lang = this.lang;
  }
}

export const locale = new Locale();

export const t = locale.t;
export const tPlural = locale.tPlural;

export async function loadSystemLocale(): Promise<string> {
  try {
    return await commands.localeGet();
  } catch {
    return 'en';
  }
}
