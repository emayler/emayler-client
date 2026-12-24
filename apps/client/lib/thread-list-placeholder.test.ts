import { describe, expect, it } from 'vitest';
import { shouldKeepPreviousThreadData } from './thread-list-placeholder';

const key = (input: Record<string, unknown>) => [['mail', 'listThreads'], { input, type: 'infinite' }] as const;

describe('thread list previous data', () => {
  it('keeps data for search changes within the same folder and labels', () => {
    expect(
      shouldKeepPreviousThreadData(key({ q: '', folder: 'inbox', labelIds: ['a'] }), {
        folder: 'inbox',
        labelIds: ['a'],
      }),
    ).toBe(true);
  });

  it('drops data when switching folders or label filters', () => {
    expect(
      shouldKeepPreviousThreadData(key({ q: '', folder: 'inbox', labelIds: [] }), {
        folder: 'sent',
        labelIds: [],
      }),
    ).toBe(false);
    expect(
      shouldKeepPreviousThreadData(key({ q: '', folder: 'inbox', labelIds: ['a'] }), {
        folder: 'inbox',
        labelIds: ['b'],
      }),
    ).toBe(false);
    expect(
      shouldKeepPreviousThreadData(key({ q: '', folder: 'inbox', labelIds: ['a'] }), {
        folder: 'inbox',
        labelIds: ['a', 'b'],
      }),
    ).toBe(false);
  });

  it('ignores missing/corrupt previous keys', () => {
    expect(shouldKeepPreviousThreadData(undefined, { folder: 'inbox' })).toBe(false);
    expect(shouldKeepPreviousThreadData([['mail']], { folder: 'inbox' })).toBe(false);
  });
});
