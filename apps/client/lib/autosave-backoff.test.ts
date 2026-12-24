import { describe, expect, it } from 'vitest';
import { autosaveDelay } from './autosave-backoff';

describe('autosaveDelay', () => {
  it('is 3s with no failures', () => expect(autosaveDelay(0)).toBe(3000));
  it('doubles per failure', () => {
    expect(autosaveDelay(1)).toBe(6000);
    expect(autosaveDelay(3)).toBe(24000);
  });
  it('is capped and tolerates bad input', () => {
    expect(autosaveDelay(50)).toBe(300000);
    expect(autosaveDelay(-2)).toBe(3000);
  });
});
