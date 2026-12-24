import { describe, expect, it } from 'vitest';
import { anchorSelector, normalize, searchSettings, type SearchableSetting } from './settings-search';

const entry = (id: string | null, label: string, terms: string[] = [], pageTitle = 'Page'): SearchableSetting => ({
  id,
  page: '/settings/x',
  pageTitle,
  label,
  terms,
});

describe('searchSettings', () => {
  const entries = [
    entry('sig', 'Personal signature', [], 'Composing'),
    entry('images', 'Display External Images', ['Trusted senders'], 'Privacy & Security'),
    entry('tz', 'Time zone', ['Zeitzone'], 'General'),
    entry(null, 'Appearance'),
  ];
  it('finds a setting by its label, terms and page title', () => {
    expect(searchSettings('signature', entries).map((e) => e.id)).toEqual(['sig']);
    expect(searchSettings('trusted', entries).map((e) => e.id)).toEqual(['images']);
    expect(searchSettings('privacy', entries).map((e) => e.id)).toEqual(['images']);
  });
  it('requires every word and ignores case and Latin accents', () => {
    expect(searchSettings('EXTERNAL images', entries)).toHaveLength(1);
    expect(searchSettings('external signature', entries)).toHaveLength(0);
    expect(searchSettings('zéitzone', entries).map((e) => e.id)).toEqual(['tz']);
  });
  it('returns nothing for an empty or unmatched query', () => {
    expect(searchSettings('  ', entries)).toEqual([]);
    expect(searchSettings('zzz', entries)).toEqual([]);
  });
  it('ranks label matches above page-title matches', () => {
    const list = [entry('a', 'Other', [], 'Reading'), entry('b', 'Reading width', [], 'Appearance')];
    expect(searchSettings('reading', list).map((e) => e.id)).toEqual(['b', 'a']);
  });
  it('works with non-Latin scripts without stripping meaningful marks', () => {
    const list = [entry('lang', 'भाषा'), entry('ja', 'ごみ箱')];
    expect(searchSettings('भाषा', list).map((e) => e.id)).toEqual(['lang']);
    expect(searchSettings('ごみ', list).map((e) => e.id)).toEqual(['ja']);
    expect(normalize('भाषा')).toBe('भाषा');
  });
  it('builds a safe anchor selector', () => {
    expect(anchorSelector('a.b')).toBe('[data-setting="a.b"]');
    expect(anchorSelector('a"]x')).toBe('[data-setting="a]x"]');
  });
});
