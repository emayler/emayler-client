import { readdirSync, readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import {
  LOCALE_CHUNKS,
  localeFromCookieHeader,
  preloadActiveLocaleMessages,
} from './paraglide-locale';
import {
  LOCALE_CONST_PREFIXES,
  buildLocaleChunkModule,
  splitParaglideMessageModule,
  transformParaglideMessageModule,
} from './paraglide-locale-transform';

const LOCALES = Object.keys(LOCALE_CONST_PREFIXES);

/** Minimal generated-shape module with one plain variant per locale. */
function syntheticModule(
  key = 'common_actions_close',
  dotted = 'common.actions.close',
  variantForLocale?: (locale: string, prefix: string) => string,
): string {
  const variants = LOCALES.map((locale) => {
    const prefix = LOCALE_CONST_PREFIXES[locale];
    return (
      variantForLocale?.(locale, prefix) ??
      `const ${prefix}${key} = () => {\n\treturn \`${locale}-text\`;\n};`
    );
  });
  const checks = LOCALES.map(
    (locale) => `\tif (locale === "${locale}") return ${LOCALE_CONST_PREFIXES[locale]}${key}(inputs)`,
  );
  return [
    '// eslint-disable',
    "import { getLocale, trackMessageCall, experimentalMiddlewareLocaleSplitting, isServer } from '../runtime.js';",
    '',
    ...variants,
    '',
    '/**',
    '* compiled',
    '*/',
    '/* @__NO_SIDE_EFFECTS__ */',
    `const ${key} = (inputs = {}, options = {}) => {`,
    '\tconst locale = options.locale ?? getLocale()',
    `\ttrackMessageCall("${key}", locale)`,
    ...checks,
    '\treturn en_fallback(inputs)',
    '};',
    `export { ${key} as "${dotted}" };`,
  ].join('\n');
}

/** Evaluate a generated locale chunk in isolation (strip imports, return the default export). */
function evaluateLocaleChunk(code: string): Record<string, () => string> {
  const body = code
    .split('\n')
    .filter((line) => !line.startsWith('import '))
    .join('\n')
    .replace(/export default/, 'return');
  return new Function('registry', body)({}) as Record<string, () => string>;
}

/** Build the transformed (main-bundle) dispatcher for one synthetic module, in isolation. */
function makeDispatcher(
  source: string,
): (inputs?: unknown, options?: { locale?: string }) => string {
  const split = splitParaglideMessageModule(source)!;
  const transformed = transformParaglideMessageModule(source)!;
  const body = transformed
    .split('\n')
    .filter((line) => !line.startsWith('import '))
    .join('\n')
    .replace(/export \{[^}]+\};/, `return ${split.dispatcherName};`);
  const make = new Function('getLocale', 'trackMessageCall', 'registry', body) as (
    getLocale: () => string,
    track: (id: string, locale: string) => void,
    registry: unknown,
  ) => (inputs?: unknown, options?: { locale?: string }) => string;
  return make(() => 'fr', () => {}, {});
}

describe('splitParaglideMessageModule', () => {
  it('splits every locale variant out of a generated module', () => {
    const split = splitParaglideMessageModule(syntheticModule());
    expect(split).not.toBeNull();
    expect(split!.segments.size).toBe(21);
    expect(split!.messageKey).toBe('common.actions.close');
    expect(split!.dispatcherName).toBe('common_actions_close');
    expect(split!.baseSegment).toContain('const en_common_actions_close');
    expect(split!.segments.get('de')).toContain('const de_common_actions_close');
    expect(split!.segments.get('zh_CN')).toContain('const zh_cn2_common_actions_close');
    expect(split!.imports).toContain("from '../runtime.js'");
  });

  it('returns null for unexpected shapes instead of guessing', () => {
    expect(splitParaglideMessageModule('export const x = 1;')).toBeNull();
    expect(splitParaglideMessageModule(syntheticModule().replace('const de_', 'const xx_'))).toBeNull();
  });
});

describe('transformParaglideMessageModule', () => {
  it('keeps only the base variant and adds a registry lookup with fallback', () => {
    const transformed = transformParaglideMessageModule(syntheticModule());
    expect(transformed).not.toBeNull();
    expect(transformed).toContain('const en_common_actions_close');
    expect(transformed).not.toContain('const de_common_actions_close');
    expect(transformed).not.toContain('const zh_cn2_common_actions_close');
    expect(transformed).toContain('__emaylLocaleMessages?.[locale]?.["common.actions.close"]');
    expect(transformed).toContain('return fn ? fn(inputs) : en_common_actions_close(inputs)');
    expect(transformed).toContain('export { common_actions_close as "common.actions.close" }');
  });

  it('transformed dispatcher resolves active locale, then base fallback', () => {
    const source = syntheticModule();
    const split = splitParaglideMessageModule(source)!;
    const transformed = transformParaglideMessageModule(source)!;
    const body = transformed
      .split('\n')
      .filter((line) => !line.startsWith('import '))
      .join('\n')
      .replace(/export \{[^}]+\};/, `return ${split.dispatcherName};`);
    const make = new Function('getLocale', 'trackMessageCall', 'registry', body) as (
      getLocale: () => string,
      track: (id: string, locale: string) => void,
      registry: unknown,
    ) => (inputs?: unknown, options?: { locale?: string }) => string;

    const track = () => {};
    const g = globalThis as Record<string, unknown>;
    try {
      const enFn = make(() => 'en', track, {});
      expect(enFn()).toBe('en-text');

      // No registry loaded: non-base locales fall back to English.
      delete g.__emaylLocaleMessages;
      const deFn = make(() => 'de', track, {});
      expect(deFn()).toBe('en-text');

      // Registry loaded (as after preload): active locale wins.
      g.__emaylLocaleMessages = {
        de: { 'common.actions.close': () => 'de-text' },
        zh_CN: { 'common.actions.close': () => 'zh-text' },
      };
      expect(deFn()).toBe('de-text');
      expect(deFn(undefined, { locale: 'zh_CN' })).toBe('zh-text');
      expect(deFn(undefined, { locale: 'fr' })).toBe('en-text');
    } finally {
      delete g.__emaylLocaleMessages;
    }
  });
});

describe('buildLocaleChunkModule', () => {
  it('emits only the requested locale with a keyed default export', () => {
    const code = buildLocaleChunkModule(
      [{ fileName: 'common_actions_close.js', source: syntheticModule() }],
      'de',
      '/abs/paraglide/registry.js',
    );
    expect(code).toContain('const de_common_actions_close');
    expect(code).not.toContain('const en_common_actions_close');
    expect(code).toContain('"common.actions.close": de_common_actions_close');
    expect(code).toContain('import * as registry from "/abs/paraglide/registry.js"');
    expect(() => buildLocaleChunkModule([], 'xx', '/abs/registry.js')).toThrow(/Unknown locale/);
  });

  it('drops English-alias segments for untranslated keys so the chunk loads and the dispatcher falls back', () => {
    const translated = syntheticModule();
    // Paraglide's untranslated shape: the fr variant aliases the en binding.
    const untranslated = syntheticModule(
      'common_actions_retry',
      'common.actions.retry',
      (locale, prefix) =>
        locale === 'fr'
          ? `const ${prefix}common_actions_retry = en_common_actions_retry;`
          : `const ${prefix}common_actions_retry = () => {\n\treturn \`${locale}-text\`;\n};`,
    );
    const code = buildLocaleChunkModule(
      [
        { fileName: 'common_actions_close.js', source: translated },
        { fileName: 'common_actions_retry.js', source: untranslated },
      ],
      'fr',
      '/abs/paraglide/registry.js',
    );
    expect(code).not.toContain('en_common_actions_retry');
    expect(code).not.toContain('const fr_common_actions_retry');
    expect(code).not.toContain('"common.actions.retry"');

    // Evaluating the chunk in isolation must not throw (pre-fix the alias
    // threw ReferenceError for the missing en binding, losing every key).
    const messages = evaluateLocaleChunk(code);
    expect(messages['common.actions.close']()).toBe('fr-text');
    expect(messages['common.actions.retry']).toBeUndefined();

    const g = globalThis as Record<string, unknown>;
    try {
      g.__emaylLocaleMessages = { fr: messages };
      expect(makeDispatcher(translated)(undefined, { locale: 'fr' })).toBe('fr-text');
      // Missing from the fr chunk: dispatcher falls back to the English text.
      expect(makeDispatcher(untranslated)(undefined, { locale: 'fr' })).toBe('en-text');
    } finally {
      delete g.__emaylLocaleMessages;
    }
  });

  it('drops segments whose body references the English binding', () => {
    const bodyFallback = syntheticModule(
      'common_actions_save',
      'common.actions.save',
      (locale, prefix) =>
        locale === 'fr'
          ? `const ${prefix}common_actions_save = (inputs) => en_common_actions_save(inputs);`
          : `const ${prefix}common_actions_save = () => {\n\treturn \`${locale}-text\`;\n};`,
    );
    const code = buildLocaleChunkModule(
      [{ fileName: 'common_actions_save.js', source: bodyFallback }],
      'fr',
      '/abs/paraglide/registry.js',
    );
    expect(code).not.toContain('en_common_actions_save');
    const messages = evaluateLocaleChunk(code);
    expect(messages['common.actions.save']).toBeUndefined();
  });
});

describe('real paraglide output', () => {
  const messagesDir = fileURLToPath(new URL('../paraglide/messages', import.meta.url));
  const files = readdirSync(messagesDir).filter(
    (name) => name.endsWith('.js') && name !== '_index.js',
  );
  const realModules = files.map((fileName) => ({
    fileName,
    source: readFileSync(`${messagesDir}/${fileName}`, 'utf8'),
  }));

  it('splits every generated message module', () => {
    expect(files.length).toBeGreaterThan(1000);
    const failures: string[] = [];
    for (const { fileName, source } of realModules) {
      const split = splitParaglideMessageModule(source);
      if (!split || split.segments.size !== 21) failures.push(fileName);
    }
    expect(failures).toEqual([]);
  });

  // Every (module, locale) chunk must evaluate in isolation without a
  // ReferenceError, and the whole-locale chunk as shipped must load and must
  // not reference any locale binding it does not define. Untranslated keys
  // (English aliases) are dropped, leaving the dispatcher to fall back.
  for (const locale of LOCALES.filter((name) => name !== 'en')) {
    it(`loads every real module chunk for ${locale} in isolation`, () => {
      const failures: string[] = [];
      for (const mod of realModules) {
        const code = buildLocaleChunkModule([mod], locale, '/abs/paraglide/registry.js');
        try {
          evaluateLocaleChunk(code);
        } catch (error) {
          failures.push(
            `${mod.fileName}: ${error instanceof Error ? error.message : String(error)}`,
          );
        }
      }
      expect(failures).toEqual([]);

      const chunkCode = buildLocaleChunkModule(realModules, locale, '/abs/paraglide/registry.js');
      const messages = evaluateLocaleChunk(chunkCode);
      expect(Object.keys(messages).length).toBeGreaterThan(900);
      expect(messages['common.actions.close']).toBeTypeOf('function');
      // Every key is translated now, so the former untranslated probe resolves too
      // (the fallback aliasing path is covered by the synthetic chunk test above).
      expect(messages['common.unifiedInbox.accountsUnavailable']).toBeTypeOf('function');

      const defined = new Set(
        [...chunkCode.matchAll(/\bconst (\w+) =/g)].map((match) => match[1]),
      );
      const bindingRe = new RegExp(
        `\\b(?:${Object.values(LOCALE_CONST_PREFIXES).join('|')})[A-Za-z0-9_]+\\b`,
        'g',
      );
      const undefinedRefs = [...new Set(chunkCode.match(bindingRe) ?? [])].filter(
        (name) => !defined.has(name),
      );
      expect(undefinedRefs).toEqual([]);
    });
  }
});

describe('locale loader', () => {
  it('lists one lazy chunk per non-base locale', () => {
    expect(LOCALE_CHUNKS).toHaveLength(20);
    expect(LOCALE_CHUNKS).toContain('de');
    expect(LOCALE_CHUNKS).toContain('zh_CN');
    expect(LOCALE_CHUNKS).not.toContain('en');
  });

  it('parses the paraglide locale cookie', () => {
    expect(localeFromCookieHeader('PARAGLIDE_LOCALE=de; other=1')).toBe('de');
    expect(localeFromCookieHeader('other=1; PARAGLIDE_LOCALE=zh_CN')).toBe('zh_CN');
    expect(localeFromCookieHeader('other=1')).toBeNull();
    expect(localeFromCookieHeader('')).toBeNull();
  });

  it('preload is a no-op without a DOM (SSR/tests)', async () => {
    await expect(preloadActiveLocaleMessages()).resolves.toBeUndefined();
  });
});
