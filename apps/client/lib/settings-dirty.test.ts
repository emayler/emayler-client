import { describe, expect, it } from 'vitest';
import { changedFields, isDirty, sameValues } from './settings-dirty';

describe('settings dirty check', () => {
  const saved = { mailboxName: 'Work', personalSignature: '' };
  it('is clean until a value actually differs', () => {
    expect(isDirty({}, saved)).toBe(false);
    expect(isDirty({ mailboxName: 'Work' }, saved)).toBe(false);
    expect(isDirty({ personalSignature: '' }, saved)).toBe(false);
  });
  it('is dirty again after editing, and clean after reverting', () => {
    expect(isDirty({ mailboxName: 'Work2' }, saved)).toBe(true);
    expect(isDirty({ mailboxName: 'Work' }, saved)).toBe(false);
  });
  it('only sends fields that changed', () => {
    expect(changedFields({ mailboxName: 'Home', personalSignature: '' }, saved)).toEqual({ mailboxName: 'Home' });
  });
  it('treats a missing saved value as empty', () => {
    expect(isDirty({ newKey: '' }, saved)).toBe(false);
    expect(isDirty({ newKey: 'x' }, saved)).toBe(true);
  });
  it('compares flat appearance objects by value', () => {
    expect(sameValues({ a: 1, b: true }, { a: 1, b: true })).toBe(true);
    expect(sameValues({ a: 1, b: true }, { a: 1, b: false })).toBe(false);
  });
});

describe('withoutSubmitted', () => {
  it('drops submitted fields but keeps ones edited again while saving', async () => {
    const { withoutSubmitted } = await import('./settings-dirty');
    expect(withoutSubmitted({ a: '1', b: '2', c: '3' }, { a: '1', b: '2' })).toEqual({ c: '3' });
    expect(withoutSubmitted({ a: '1b', b: '2' }, { a: '1', b: '2' })).toEqual({ a: '1b' });
  });
});
