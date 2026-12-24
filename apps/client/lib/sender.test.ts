import { describe, expect, it } from 'vitest';
import { senderProblem } from './sender';

const choices = [
  { email: 'me@example.test', primary: true },
  { email: 'shop@example.test', expiresAt: 1000 },
  { email: 'other@example.test', expiresAt: null },
];

describe('composer sender checks', () => {
  it('accepts active senders independently of case', () => {
    expect(senderProblem('ME@example.test', choices)).toBeNull();
    expect(senderProblem('SHOP@example.test', choices, 999)).toBeNull();
    expect(senderProblem('other@example.test', choices)).toBeNull();
  });

  it('blocks a restored sender at expiry and after an account switch', () => {
    expect(senderProblem('shop@example.test', choices, 1000)).toMatch(/expired/);
    expect(senderProblem('shop@example.test', choices.slice(0, 1))).toMatch(/unavailable/);
  });

  it('requires a resolved address even when a primary exists', () => {
    expect(senderProblem('', choices)).toBeTruthy();
    expect(senderProblem('me@example.test', [])).toBeTruthy();
  });
});
