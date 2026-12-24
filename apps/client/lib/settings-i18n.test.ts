import fs from 'node:fs';
import path from 'node:path';
import { describe, expect, it } from 'vitest';

const root = process.cwd();
const locales = fs
  .readdirSync(path.join(root, 'messages'))
  .filter((f) => f.endsWith('.json'))
  .map((f) => f.replace('.json', ''));
const catalog = (locale: string) =>
  JSON.parse(fs.readFileSync(path.join(root, 'messages', `${locale}.json`), 'utf8')) as Record<string, unknown>;
function lookup(tree: Record<string, unknown>, key: string): unknown {
  return key.split('.').reduce<unknown>((node, part) => (node as Record<string, unknown> | undefined)?.[part], tree);
}
function sources(dir: string, out: string[] = []): string[] {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    if (entry.name === 'node_modules' || entry.name === 'paraglide' || entry.name === 'dist') continue;
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) sources(full, out);
    else if (/\.(ts|tsx)$/.test(entry.name) && !entry.name.includes('.test.')) out.push(full);
  }
  return out;
}
const files = ['app', 'components', 'config', 'hooks'].flatMap((d) => sources(path.join(root, d)));
const text = new Map(files.map((f) => [f, fs.readFileSync(f, 'utf8')]));
const all = [...text.values()].join('\n');

describe('settings search entries', () => {
  const registry = text.get(path.join(root, 'config/settings-search.ts'))!;
  const ids = [...registry.matchAll(/\{ id: '([^']+)', page:/g)].map((x) => x[1]!);
  const fallback = Object.keys(JSON.parse(
    (registry.match(/SETTING_FALLBACK[^=]*= (\{[^}]*\})/)![1]!).replace(/(\w+):/g, '"$1":').replace(/'/g, '"'),
  ));

  it('has entries', () => expect(ids.length).toBeGreaterThan(20));

  it('has a row carrying every searchable id, so no result is a dead end', () => {
    const anchored = new Set<string>();
    for (const m of all.matchAll(/data-setting="([^"]+)"/g)) anchored.add(m[1]!);
    for (const m of all.matchAll(/anchor="([^"]+)"/g)) anchored.add(m[1]!);
    // The mail appearance rows take their id from the control name.
    for (const m of all.matchAll(/\b(?:choice|toggle)\('([A-Za-z]+)'/g)) anchored.add(m[1]!);
    const missing = ids.filter((id) => !anchored.has(id) && !fallback.includes(id));
    expect(missing).toEqual([]);
  });

  it('only uses messages that exist in every locale', () => {
    const keys = new Set([...registry.matchAll(/m\['([^']+)'\]/g)].map((x) => x[1]!));
    for (const locale of locales) {
      const tree = catalog(locale);
      const missing = [...keys].filter((k) => typeof lookup(tree, k) !== 'string');
      expect({ locale, missing }).toEqual({ locale, missing: [] });
    }
  });

  it('has unique ids', () => expect(new Set(ids).size).toBe(ids.length));
});

describe('settings UI strings', () => {
  const used = new Set([...all.matchAll(/m\['(pages\.settings\.ui\.[A-Za-z]+)'\]/g)].map((x) => x[1]!));
  const english = catalog('en');

  it('are referenced and defined', () => {
    expect(used.size).toBeGreaterThan(60);
    for (const key of used) expect(typeof lookup(english, key), key).toBe('string');
  });

  it('exist in all 21 locales with the same placeholders', () => {
    expect(locales).toHaveLength(21);
    for (const locale of locales) {
      const tree = catalog(locale);
      for (const key of used) {
        const value = lookup(tree, key);
        expect(typeof value, `${locale}:${key}`).toBe('string');
        const placeholders = (s: string) => [...s.matchAll(/\{(\w+)\}/g)].map((x) => x[1]).sort();
        expect(placeholders(value as string), `${locale}:${key}`).toEqual(placeholders(lookup(english, key) as string));
      }
    }
  });

  it('are translated, not English copies', () => {
    const copies: string[] = [];
    for (const locale of locales.filter((l) => l !== 'en')) {
      const tree = catalog(locale);
      for (const key of used) {
        const en = lookup(english, key) as string;
        // Single short words (Test, Standard, Compact…) legitimately match in some languages.
        if (!/\s/.test(en)) continue;
        if (lookup(tree, key) === en) copies.push(`${locale}:${key}`);
      }
    }
    expect(copies).toEqual([]);
  });

  it('uses one term, Trash, for the deleted-mail folder in English', () => {
    const bin = ['common.actions.movingToBin', 'common.actions.movedToBin', 'common.actions.Bin', 'common.actions.failedToMoveToBin', 'common.commandPalette.commands.goToBin', 'common.mail.deleteFromBin', 'common.mail.moveToBin', 'common.mail.restoreFromBin', 'pages.settings.shortcuts.actions.goToBin', 'navigation.sidebar.bin'];
    for (const key of bin) expect(String(lookup(english, key)), key).toMatch(/trash/i);
    for (const key of bin) expect(String(lookup(english, key)), key).not.toMatch(/\bbin\b/i);
  });
});

describe('message catalog parity', () => {
  const english = catalog('en');
  // Plural messages are arrays (leaves); plain messages are strings.
  type Leaf = string | unknown[];
  const flatten = (tree: Record<string, unknown>, prefix = ''): Record<string, Leaf> =>
    Object.entries(tree).reduce<Record<string, Leaf>>((out, [key, value]) => {
      if (key === '$schema') return out;
      if (typeof value === 'string' || Array.isArray(value)) out[prefix + key] = value;
      else Object.assign(out, flatten(value as Record<string, unknown>, `${prefix}${key}.`));
      return out;
    }, {});
  const text = (leaf: Leaf | undefined) => (typeof leaf === 'string' ? leaf : JSON.stringify(leaf));
  const flatEnglish = flatten(english);
  const placeholders = (s: string) => [...s.matchAll(/\{(\w+)\}/g)].map((x) => x[1]).sort();
  // Proper nouns that legitimately read the same in every language.
  const sameInEveryLanguage = new Set([
    'pages.settings.smart.providerApple',
    'pages.settings.ai.deepseekFree',
    'pages.settings.ai.promptAria',
    'pages.settings.connections.imap.ssl',
    'pages.settings.connections.imap.starttls',
  ]);

  it('has every English key in every locale, with identical placeholders', () => {
    for (const locale of locales.filter((l) => l !== 'en')) {
      const flat = flatten(catalog(locale));
      const missing = Object.keys(flatEnglish).filter((k) => flat[k] === undefined);
      expect({ locale, missing }).toEqual({ locale, missing: [] });
      const mismatched = Object.keys(flatEnglish).filter(
        (k) =>
          typeof flatEnglish[k] === 'string' &&
          JSON.stringify(placeholders(text(flat[k]))) !==
            JSON.stringify(placeholders(flatEnglish[k] as string)),
      );
      expect({ locale, mismatched }).toEqual({ locale, mismatched: [] });
    }
  });

  it('translates the AI, smart, vault, auth, assistant and IMAP strings', () => {
    const scoped = Object.keys(flatEnglish).filter(
      (k) =>
        /^pages\.(assistant|auth|settings\.(ai|smart|vault))\./.test(k) ||
        k.startsWith('pages.settings.connections.imap.') ||
        k.startsWith('pages.settings.connections.emayler.') ||
        k.startsWith('common.unifiedInbox.'),
    );
    expect(scoped.length).toBeGreaterThan(250);
    const copies: string[] = [];
    for (const locale of locales.filter((l) => l !== 'en')) {
      const flat = flatten(catalog(locale));
      for (const key of scoped) {
        if (sameInEveryLanguage.has(key) || typeof flatEnglish[key] !== 'string') continue;
        if (!/\s/.test(flatEnglish[key] as string)) continue;
        if (flat[key] === flatEnglish[key]) copies.push(`${locale}:${key}`);
      }
    }
    expect(copies).toEqual([]);
  });

  it('only references messages defined in English', () => {
    const used = new Set([...all.matchAll(/\bm\['([A-Za-z0-9_.]+)'\]/g)].map((x) => x[1]!));
    const missing = [...used].filter((k) => flatEnglish[k] === undefined);
    expect(missing).toEqual([]);
  });
});
