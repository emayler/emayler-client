/**
 * Active-locale message loading for the locale-split client bundle.
 *
 * Paraglide's compiled message modules ship every locale in the main bundle
 * by default. The Vite plugin in vite.config.ts rewrites them (client build
 * only) to keep just the base (`en`) variants plus a registry lookup, and
 * emits one lazy chunk per other locale (`virtual:emayl-locale/<locale>`,
 * built by `buildLocaleChunkModule`). `preloadActiveLocaleMessages` runs in
 * entry.client before hydration: it reads the same `PARAGLIDE_LOCALE` cookie
 * Paraglide's `getLocale()` uses, loads that locale's chunk when it is not
 * the base locale, and registers it on `globalThis.__emaylLocaleMessages` so
 * the synchronous `m['key']()` calls resolve in the active locale. English
 * (the default) needs no chunk and no delay. Any failure leaves the English
 * fallback in place rather than blocking startup.
 */

export const PARAGLIDE_LOCALE_COOKIE = 'PARAGLIDE_LOCALE';

type LocaleMessageFn = (inputs?: unknown) => string;

declare global {
  interface Window {
    __emaylLocaleMessages?: Record<string, Record<string, LocaleMessageFn>>;
  }
}

/** Parse the active locale out of a `document.cookie` string, or null. */
export function localeFromCookieHeader(cookie: string): string | null {
  for (const part of cookie.split(';')) {
    const [name, ...rest] = part.split('=');
    if (name?.trim() === PARAGLIDE_LOCALE_COOKIE) {
      const value = rest.join('=').trim();
      return value ? decodeURIComponent(value) : null;
    }
  }
  return null;
}

const chunkLoaders: Record<string, () => Promise<{ default: Record<string, LocaleMessageFn> }>> = {
  ar: () => import('virtual:emayl-locale/ar'),
  ca: () => import('virtual:emayl-locale/ca'),
  cs: () => import('virtual:emayl-locale/cs'),
  de: () => import('virtual:emayl-locale/de'),
  es: () => import('virtual:emayl-locale/es'),
  fa: () => import('virtual:emayl-locale/fa'),
  fr: () => import('virtual:emayl-locale/fr'),
  hi: () => import('virtual:emayl-locale/hi'),
  hu: () => import('virtual:emayl-locale/hu'),
  ja: () => import('virtual:emayl-locale/ja'),
  ko: () => import('virtual:emayl-locale/ko'),
  lv: () => import('virtual:emayl-locale/lv'),
  nl: () => import('virtual:emayl-locale/nl'),
  pl: () => import('virtual:emayl-locale/pl'),
  pt: () => import('virtual:emayl-locale/pt'),
  ru: () => import('virtual:emayl-locale/ru'),
  tr: () => import('virtual:emayl-locale/tr'),
  vi: () => import('virtual:emayl-locale/vi'),
  zh_CN: () => import('virtual:emayl-locale/zh_CN'),
  zh_TW: () => import('virtual:emayl-locale/zh_TW'),
};

/** Locales with a lazy chunk (everything except the base locale). */
export const LOCALE_CHUNKS = Object.keys(chunkLoaders);

/**
 * Load the active locale's messages (if any) before first render. Resolves
 * immediately for the base locale / no cookie / unknown locale, and never
 * rejects: a failed chunk load just leaves English strings in place.
 */
export async function preloadActiveLocaleMessages(): Promise<void> {
  if (typeof document === 'undefined') return;
  const locale = localeFromCookieHeader(document.cookie);
  if (!locale || locale === 'en') return;
  const load = chunkLoaders[locale];
  if (!load) return;
  try {
    const mod = await load();
    window.__emaylLocaleMessages = {
      ...window.__emaylLocaleMessages,
      [locale]: mod.default,
    };
  } catch (error) {
    console.warn(`[emayl] failed to load locale messages for ${locale}:`, error);
  }
}
