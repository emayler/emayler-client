/**
 * Pure string transforms that split Paraglide's compiled message modules per
 * locale. Used by the Vite plugin in vite.config.ts (client environment only)
 * and unit-tested in paraglide-locale-transform.test.ts. No fs/React imports
 * here so the functions stay trivially testable.
 *
 * Paraglide compiles every message into one module containing all 21 locales
 * (e.g. `const en_common_actions_close = ...`, `const de_common_actions_close
 * = ...`, plus a dispatcher). Shipping that for every message costs ~860 KB
 * minified even though a session only ever renders one locale. The split:
 *
 * - the client bundle keeps only the base (`en`) variant plus a dispatcher
 *   that looks the active locale up in `globalThis.__emaylLocaleMessages`
 *   (populated by `preloadActiveLocaleMessages` in lib/paraglide-locale.ts
 *   before hydration) and falls back to English when a locale was not loaded;
 * - each non-base locale becomes a lazy virtual chunk
 *   (`virtual:emayl-locale/<locale>`) carrying just that locale's variants.
 *   Variants for keys with no translation in that locale (Paraglide emits a
 *   `const <locale>_<key> = en_<key>` alias) are dropped from the chunk: the
 *   English binding is not in the chunk's scope, so keeping the alias would
 *   throw a ReferenceError at load. The dispatcher above then supplies the
 *   English text for the missing key.
 *
 * Any module that does not match the expected generated shape is left
 * untouched (transform returns null), so a Paraglide format change degrades
 * to the previous all-locales bundle instead of breaking the build.
 */

/** Locale code -> generated const prefix (`zh_CN` compiles to `zh_cn2_`). */
export const LOCALE_CONST_PREFIXES: Record<string, string> = {
  en: 'en_',
  ar: 'ar_',
  ca: 'ca_',
  cs: 'cs_',
  de: 'de_',
  es: 'es_',
  fr: 'fr_',
  hi: 'hi_',
  nl: 'nl_',
  ja: 'ja_',
  ko: 'ko_',
  lv: 'lv_',
  pl: 'pl_',
  pt: 'pt_',
  ru: 'ru_',
  tr: 'tr_',
  hu: 'hu_',
  fa: 'fa_',
  vi: 'vi_',
  zh_CN: 'zh_cn2_',
  zh_TW: 'zh_tw2_',
};

const BASE_LOCALE = 'en';

export interface SplitMessageModule {
  /** Import statements, verbatim (may reference `registry`). */
  imports: string;
  /** Base-locale const declaration, verbatim. */
  baseSegment: string;
  /** locale -> const declaration for that locale, verbatim (includes base). */
  segments: Map<string, string>;
  /** Dispatcher const name, e.g. `common_actions_close`. */
  dispatcherName: string;
  /** Dotted message key, e.g. `common.actions.close`. */
  messageKey: string;
  /** Message id passed to trackMessageCall in the original dispatcher. */
  trackId: string;
}

const EXPORT_RE = /export\s*\{\s*(\w+)\s+as\s+"([^"]+)"\s*\}/;
const TRACK_RE = /trackMessageCall\("([^"]+)"/;

/**
 * Split one generated message module into its per-locale const declarations.
 * Returns null when the shape is not exactly the expected generated form.
 */
export function splitParaglideMessageModule(source: string): SplitMessageModule | null {
  const exportMatch = EXPORT_RE.exec(source);
  if (!exportMatch) return null;
  const [, dispatcherName, messageKey] = exportMatch;
  const trackMatch = TRACK_RE.exec(source);
  if (!trackMatch) return null;

  // Boundaries: a locale const starts at column 0 (`\nconst <prefix>`); the
  // last segment ends where the dispatcher JSDoc begins (`\n/**`).
  const boundaries: { locale: string; start: number }[] = [];
  const constRe = /\nconst (\w+)/g;
  let m: RegExpExecArray | null;
  while ((m = constRe.exec(source)) !== null) {
    const name = m[1];
    for (const [locale, prefix] of Object.entries(LOCALE_CONST_PREFIXES)) {
      if (name.startsWith(prefix)) {
        boundaries.push({ locale, start: m.index + 1 });
        break;
      }
    }
  }
  if (boundaries.length !== Object.keys(LOCALE_CONST_PREFIXES).length) return null;

  const jsdocStart = source.indexOf('\n/**', boundaries[boundaries.length - 1].start);
  if (jsdocStart === -1) return null;

  const segments = new Map<string, string>();
  for (let i = 0; i < boundaries.length; i++) {
    const end =
      i + 1 < boundaries.length ? boundaries[i + 1].start - 1 : jsdocStart;
    const segment = source.slice(boundaries[i].start, end).trim();
    if (!segment.startsWith('const ')) return null;
    segments.set(boundaries[i].locale, segment);
  }
  // Every locale exactly once.
  if (segments.size !== Object.keys(LOCALE_CONST_PREFIXES).length) return null;
  const baseSegment = segments.get(BASE_LOCALE);
  if (!baseSegment) return null;

  // Everything before the first locale const is imports/comments; keep the
  // import lines (the base segment may reference `registry`).
  const imports = source
    .slice(0, boundaries[0].start)
    .split('\n')
    .filter((line) => line.startsWith('import '))
    .join('\n');

  return {
    imports,
    baseSegment,
    segments,
    dispatcherName,
    messageKey,
    trackId: trackMatch[1],
  };
}

/**
 * Rewrite one generated message module for the client bundle: base locale
 * only, dispatcher consults the preloaded active-locale registry and falls
 * back to the base locale. Returns null when the module shape is unexpected.
 */
export function transformParaglideMessageModule(source: string): string | null {
  const split = splitParaglideMessageModule(source);
  if (!split) return null;
  const baseName = `${LOCALE_CONST_PREFIXES[BASE_LOCALE]}${split.dispatcherName}`;
  return [
    split.imports,
    split.baseSegment,
    '/* @__NO_SIDE_EFFECTS__ */',
    `const ${split.dispatcherName} = (inputs, options = {}) => {`,
    `\tconst locale = options.locale ?? getLocale()`,
    `\ttrackMessageCall("${split.trackId}", locale)`,
    `\tif (locale === "${BASE_LOCALE}") return ${baseName}(inputs)`,
    `\tconst fn = globalThis.__emaylLocaleMessages?.[locale]?.["${split.messageKey}"]`,
    `\treturn fn ? fn(inputs) : ${baseName}(inputs)`,
    '};',
    `export { ${split.dispatcherName} as "${split.messageKey}" };`,
    '',
  ].join('\n');
}

/** Locale-prefixed generated const identifiers, e.g. `en_common_actions_close`. */
const LOCALE_BINDING_RE = new RegExp(
  `\\b(?:${Object.values(LOCALE_CONST_PREFIXES)
    .map((prefix) => prefix.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'))
    .join('|')})[A-Za-z0-9_]+\\b`,
  'g',
);

/**
 * Whether a locale segment references a generated binding other than the one
 * it defines. For untranslated keys Paraglide emits
 * `const <locale>_<key> = en_<key>`; the English binding lives in the main
 * bundle, not in this chunk, so such a segment makes the whole chunk throw
 * ReferenceError at load. Dropping it is safe because the client dispatcher
 * falls back to English when the registry has no entry for the key.
 */
function referencesForeignLocaleBinding(segment: string): boolean {
  const ownName = /^const\s+(\w+)/.exec(segment)?.[1];
  if (!ownName) return true;
  return (segment.match(LOCALE_BINDING_RE) ?? []).some((name) => name !== ownName);
}

/**
 * Build the lazy chunk module for one non-base locale from every generated
 * message module: that locale's const declarations plus a default-export map
 * from dotted message key to the variant function. Segments that reference a
 * binding defined outside the chunk (untranslated-key English aliases) are
 * omitted so the chunk never references bindings it does not define.
 * `registryImportPath` is the absolute path of paraglide's registry.js
 * (plural-rule helpers used by some variants).
 */
export function buildLocaleChunkModule(
  modules: { fileName: string; source: string }[],
  locale: string,
  registryImportPath: string,
): string {
  const prefix = LOCALE_CONST_PREFIXES[locale];
  if (!prefix) throw new Error(`Unknown locale: ${locale}`);
  const parts: string[] = [
    `import * as registry from ${JSON.stringify(registryImportPath)};`,
  ];
  const entries: string[] = [];
  for (const { source } of modules) {
    const split = splitParaglideMessageModule(source);
    if (!split) continue;
    const segment = split.segments.get(locale);
    if (!segment) continue;
    if (referencesForeignLocaleBinding(segment)) continue;
    parts.push(segment);
    entries.push(
      `${JSON.stringify(split.messageKey)}: ${prefix}${split.dispatcherName}`,
    );
  }
  parts.push(`export default { ${entries.join(', ')} };`, '');
  return parts.join('\n');
}
