import { featureMode, reviewDecision } from './smart-mail';
import { describe, it, expect } from 'vitest';
import {
  mode,
  keys,
  category,
  commitment,
  deadline,
  reminderDate,
  learnStyle,
  newsletters,
  followDraft,
  waitingOn,
  type Sample,
} from './smart-mail';
const item: Sample = {
  id: 't',
  message: 'm',
  subject: 'Budget',
  body: 'Could you confirm the budget by Friday?',
  name: 'Sam',
  from: 'sam@example.org',
  to: 'alex@example.org',
  time: '2026-12-07T14:00:00Z',
  unread: true,
  list: false,
  important: false,
};
describe('Smart mail', () => {
  it('defaults every feature to on request and isolates the switches', () => {
    expect(keys).not.toContain('search');
    for (const key of keys) expect(mode({}, key)).toBe('manual');
    expect(mode({ proof: 'auto' }, 'proof')).toBe('auto');
    expect(mode({ proof: 'auto', style: 'off' }, 'style')).toBe('off');
    expect(mode({ proof: 'auto' }, 'lists')).toBe('manual');
  });
  it('separates incoming requests, receipts, waiting and informational mail', () => {
    expect(category(item, false)).toBe('Needs reply');
    expect(category(item, true)).toBe('Waiting on');
    expect(category({ ...item, subject: 'Your receipt' }, false)).toBe('Receipts');
    expect(category({ ...item, list: true }, false)).toBe('FYI');
    expect(
      category({ ...item, body: 'Thanks!\nOn Monday Alex wrote:\nCould you confirm?' }, true),
    ).toBe('FYI');
  });
  it('ignores quoted commitments and detects the date of a promise', () => {
    expect(commitment({ ...item, body: 'Thanks.\n> I will send it tomorrow.' })).toBeUndefined();
    const promise = commitment({ ...item, body: 'Thanks. I’ll send that over Friday.' });
    expect(promise).toBe('I’ll send that over Friday.');
    expect(deadline('Please review by Friday')).toBe('by Friday');
    expect(reminderDate(promise!, item.time, new Date(2026, 11, 7))).toBe('2026-12-11T09:00');
    // In another mail timezone the suggestion is that zone's wall clock.
    const sent = '2026-12-07T03:00:00Z';
    expect(reminderDate('', sent, new Date('2026-12-07T03:00:00Z'), 'America/New_York')).toBe('2026-12-07T09:00');
    expect(reminderDate('', sent, new Date('2026-12-07T03:00:00Z'), 'Asia/Tokyo')).toBe('2026-12-08T09:00');
  });
  it('learns phrasing without retaining the example or recipient', () => {
    const style = learnStyle(['Hey Morgan,\n\nPlease check the secret project.\n\nCheers,\nAlex']);
    expect(style).not.toMatch(/Morgan|secret|Alex/);
    expect(followDraft({ ...item, recipient: 'Taylor Mills' }, style)).toMatch(
      /^Hey Taylor,[\s\S]*Cheers,$/,
    );
  });
  it('uses unread ratios and requires repeat newsletters', () => {
    const list = { ...item, list: true };
    expect(newsletters([list])).toHaveLength(0);
    expect(newsletters([list, { ...list, unread: false }])).toHaveLength(0);
    expect(newsletters([list, list, { ...list, unread: false }, item])[0]).toMatchObject({
      count: 3,
      unread: 2,
    });
  });
});

it('pauses an automatic send, blocks repeat clicks and rechecks changed drafts', () => {
  const draft = { body: 'Hello', subject: 'Re: project' };
  expect(reviewDecision(false, false, draft, '')).toBe('send');
  expect(reviewDecision(true, false, draft, '')).toBe('review');
  expect(reviewDecision(true, true, draft, '')).toBe('wait');
  expect(reviewDecision(true, false, draft, JSON.stringify(draft))).toBe('send');
  expect(reviewDecision(true, false, { ...draft, body: 'Edited' }, JSON.stringify(draft))).toBe(
    'review',
  );
});

describe('provider preferences', () => {
  it('isolates Apple, cloud and other mailbox selections', () => {
    const prefs = { 'apple:a': { proof: 'auto' }, 'cloud:a': { proof: 'off' } } as const;
    expect(featureMode(prefs, 'a', 'apple', 'proof')).toBe('auto');
    expect(featureMode(prefs, 'a', 'cloud', 'proof')).toBe('off');
    expect(featureMode(prefs, 'b', 'cloud', 'proof')).toBe('manual');
  });
  it('keeps existing opt-outs and avoids inheriting automatic cloud use', () => {
    const old = { a: { proof: 'auto', style: 'auto', lists: 'off', inbox: 'auto' } } as const;
    expect(featureMode(old, 'a', 'cloud', 'proof')).toBe('manual');
    expect(featureMode(old, 'a', 'apple', 'proof')).toBe('auto');
    expect(featureMode(old, 'a', 'cloud', 'style')).toBe('manual');
    expect(featureMode(old, 'a', 'apple', 'lists')).toBe('off');
    expect(featureMode(old, 'a', 'cloud', 'inbox')).toBe('auto');
  });
});

it('only interprets month names as calendar deadlines', () => {
  expect(deadline('Grow by adding 18 new desks')).toBeUndefined();
  expect(deadline('Please submit by Dec. 23')).toBe('by Dec. 23');
  expect(deadline('Due on September 9')).toBe('Due on September 9');
});

it('lists the people you are waiting on', () => {
  const now = Date.parse('2026-12-09T14:00:00Z');
  const sent = { ...item, from: 'Me@example.org', to: 'sam@example.org', recipient: 'Sam' };
  const rows = [
    item,
    sent,
    { ...sent, id: 'thanks', body: 'Thanks, got it.' },
    { ...sent, id: 'robot', to: 'no-reply@example.org' },
    { ...sent, id: 'self', to: 'me@example.org' },
    { ...sent, id: 'old', time: '2026-10-07T14:00:00Z' },
  ];
  expect(waitingOn(rows, ['me@example.org'], now)).toEqual([
    { id: 't', email: 'sam@example.org', name: 'Sam', subject: 'Budget' },
  ]);
});
