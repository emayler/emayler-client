import { normalizeDraftAddresses, normalizeParsedDraft } from './draft-normalize';
import { describe, expect, it } from 'vitest';

describe('normalizeDraftAddresses', () => {
  it('passes a well-formed array through as bare emails', () => {
    expect(normalizeDraftAddresses(['a@example.com', 'b@example.com'])).toEqual([
      'a@example.com',
      'b@example.com',
    ]);
  });

  it('splits the legacy joined-string shape (the crash input)', () => {
    expect(normalizeDraftAddresses('auditor@emayl.test')).toEqual(['auditor@emayl.test']);
    expect(normalizeDraftAddresses('a@example.com, b@example.com')).toEqual([
      'a@example.com',
      'b@example.com',
    ]);
  });

  it('parses display-name addresses to bare emails, quote-aware', () => {
    expect(normalizeDraftAddresses('"Doe, Jane" <jane@example.com>, bob@example.com')).toEqual([
      'jane@example.com',
      'bob@example.com',
    ]);
    expect(normalizeDraftAddresses(['Carol <carol@example.com>'])).toEqual([
      'carol@example.com',
    ]);
  });

  it('flattens mixed arrays (string entries with commas, sender objects)', () => {
    expect(
      normalizeDraftAddresses(['a@example.com, b@example.com', { email: 'c@example.com' }]),
    ).toEqual(['a@example.com', 'b@example.com', 'c@example.com']);
  });

  it('returns [] for missing/empty input and keeps unparsable text', () => {
    expect(normalizeDraftAddresses(undefined)).toEqual([]);
    expect(normalizeDraftAddresses(null)).toEqual([]);
    expect(normalizeDraftAddresses('')).toEqual([]);
    expect(normalizeDraftAddresses([])).toEqual([]);
    expect(normalizeDraftAddresses('not-an-email')).toEqual(['not-an-email']);
  });
});

describe('normalizeParsedDraft', () => {
  it('coerces string to/cc/bcc to arrays and preserves other fields', () => {
    const draft = {
      id: 'd1',
      subject: 'Hi',
      content: '<p>x</p>',
      to: 'a@example.com, b@example.com',
      cc: 'Carol <carol@example.com>',
      bcc: undefined,
    };
    expect(normalizeParsedDraft(draft)).toEqual({
      id: 'd1',
      subject: 'Hi',
      content: '<p>x</p>',
      to: ['a@example.com', 'b@example.com'],
      cc: ['carol@example.com'],
      bcc: [],
    });
  });

  it('is idempotent on already-correct drafts', () => {
    const draft = { id: 'd2', to: ['a@example.com'], cc: [], bcc: ['b@example.com'] };
    expect(normalizeParsedDraft(normalizeParsedDraft(draft))).toEqual(draft);
  });
});
