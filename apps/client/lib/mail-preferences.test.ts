import { expect, it } from 'vitest';
import { preferredSender } from './sender';
import { getMailTimezone, setMailTimezone, getBrowserTimezone } from './timezones';

it('never picks a sender from a different mailbox or an expired address', () => {
  const choices = [{email: 'base@example.test', primary: true}, {email: 'old@example.test', expiresAt: 1}];
  expect(preferredSender('other@example.test', choices)).toBe(choices[0].email);
  expect(preferredSender('old@example.test', choices)).toBe(choices[0].email);
  expect(preferredSender('other@example.test', [])).toBe('');
});
it('honors UTC and switches back to system time', () => {
  setMailTimezone('UTC');
  expect(getMailTimezone()).toBe('UTC');
  setMailTimezone('auto');
  expect(getMailTimezone()).toBe(getBrowserTimezone());
});
