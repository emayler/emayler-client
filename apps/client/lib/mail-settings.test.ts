import { expect, it, vi } from 'vitest';
import { blockedBy, blockRule, type Filter } from './mail-settings';

vi.mock('@/lib/dav/store', () => ({ call: vi.fn() }));

it('tells blocked senders from other filters', () => {
  const rule = (over: Partial<Filter>): Filter => ({ id: 'f', enabled: true, ...blockRule('Spam@Example.com'), ...over });
  expect(blockedBy(rule({}))).toBe('spam@example.com');
  expect(blockedBy(rule({ action_params: { folder: 'Archive' } }))).toBeNull();
  expect(blockedBy(rule({ conditions: { from_address: 'a@b.c', subject_contains: 'x' } }))).toBeNull();
  expect(blockedBy(rule({ conditions: { from_contains: 'a@b.c' } }))).toBeNull();
  expect(blockedBy(rule({ action: 'mark_flagged' }))).toBeNull();
});
