/**
 * Settings search matching. Pure so it can be tested without the UI: callers
 * resolve each entry's localized text first, so the same code works in every
 * locale.
 */
export type SearchableSetting = {
  /** Anchor id (`data-setting`) of the setting row; null for a whole page. */
  id: string | null;
  page: string;
  pageTitle: string;
  label: string;
  /** Other localized words that should find this setting. */
  terms: string[];
};

/** Lowercase, trim, and drop Latin accents only (never marks that carry meaning in Hindi/Arabic/etc.). */
export function normalize(text: string): string {
  return text
    .normalize('NFD')
    .replace(/[\u0300-\u036f]/g, '')
    .normalize('NFC')
    .toLocaleLowerCase()
    .replace(/\s+/g, ' ')
    .trim();
}

/**
 * Every whitespace-separated word of the query must appear in the setting's
 * label, page title or terms. Label matches rank first, then terms, then page.
 */
export function searchSettings<T extends SearchableSetting>(query: string, entries: readonly T[]): T[] {
  const tokens = normalize(query).split(' ').filter(Boolean);
  if (!tokens.length) return [];
  const ranked: { entry: T; score: number; index: number }[] = [];
  entries.forEach((entry, index) => {
    const label = normalize(entry.label);
    const withTerms = `${label} ${entry.terms.map(normalize).join(' ')}`;
    const everything = `${withTerms} ${normalize(entry.pageTitle)}`;
    if (!tokens.every((t) => everything.includes(t))) return;
    const score = tokens.every((t) => label.includes(t))
      ? label.startsWith(tokens[0]!) ? 0 : 1
      : tokens.every((t) => withTerms.includes(t)) ? 2 : 3;
    ranked.push({ entry, score, index });
  });
  return ranked.sort((a, b) => a.score - b.score || a.index - b.index).map((r) => r.entry);
}

/** Selector for the element carrying a setting's anchor id. */
export function anchorSelector(id: string): string {
  return `[data-setting="${id.replace(/["\\]/g, '')}"]`;
}
