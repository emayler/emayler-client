import { describe, expect, it } from 'vitest';
import { isPlainBodyClick, shouldRestoreBodyFocus } from './mail-body-focus';

describe('isPlainBodyClick', () => {
  it('treats a stationary press as a click', () => {
    expect(isPlainBodyClick({ x: 10, y: 10 }, { x: 10, y: 10 })).toBe(true);
  });

  it('tolerates a few px of jitter', () => {
    expect(isPlainBodyClick({ x: 10, y: 10 }, { x: 14, y: 17 })).toBe(true);
  });

  it('treats a text-selection drag as not a click', () => {
    expect(isPlainBodyClick({ x: 10, y: 10 }, { x: 90, y: 12 })).toBe(false);
    expect(isPlainBodyClick({ x: 10, y: 10 }, { x: 12, y: 60 })).toBe(false);
  });

  it('requires both points', () => {
    expect(isPlainBodyClick(null, { x: 1, y: 1 })).toBe(false);
    expect(isPlainBodyClick({ x: 1, y: 1 }, null)).toBe(false);
    expect(isPlainBodyClick(undefined, undefined)).toBe(false);
  });
});

describe('shouldRestoreBodyFocus', () => {
  it('restores focus after a plain click with no parent selection', () => {
    expect(shouldRestoreBodyFocus({ x: 5, y: 5 }, { x: 6, y: 5 }, '')).toBe(true);
  });

  it('keeps frame focus after a drag so Cmd+C of the frame selection works', () => {
    expect(shouldRestoreBodyFocus({ x: 5, y: 5 }, { x: 120, y: 5 }, '')).toBe(false);
  });

  it('never steals focus while the parent document has a selection', () => {
    expect(shouldRestoreBodyFocus({ x: 5, y: 5 }, { x: 5, y: 5 }, 'selected')).toBe(false);
  });
});
