import { describe, expect, it } from 'vitest';
import { draftAccountFor, draftAccountInput, rememberDraftAccount } from './draft-account';

describe('draft account pinning', () => {
  it('pins a restored draft to its account and trims ids', () => {
    rememberDraftAccount(' draft_restored_1 ', ' acc-a ');
    expect(draftAccountFor('draft_restored_1')).toBe('acc-a');
    expect(draftAccountInput('draft_restored_1')).toEqual({ accountId: 'acc-a' });
  });

  it('adds nothing for unpinned, empty or missing ids', () => {
    rememberDraftAccount('', 'acc-a');
    rememberDraftAccount('d2', '');
    expect(draftAccountInput('d2')).toEqual({});
    expect(draftAccountInput(null)).toEqual({});
    expect(draftAccountInput(undefined)).toEqual({});
  });
});
