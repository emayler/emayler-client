import { resolveRowClickAction } from './mail-row-click';
import { describe, expect, it } from 'vitest';

describe('resolveRowClickAction', () => {
  it('opens the thread on a plain click with no modifiers', () => {
    expect(resolveRowClickAction({}, false)).toBe('open');
    expect(resolveRowClickAction({ metaKey: false, ctrlKey: false, shiftKey: false }, false)).toBe(
      'open',
    );
  });

  it('opens on keyboard activation (no click event)', () => {
    expect(resolveRowClickAction(undefined, false)).toBe('open');
    expect(resolveRowClickAction(null, false)).toBe('open');
  });

  it('bulk-selects only when Cmd/Ctrl is held on the click itself', () => {
    expect(resolveRowClickAction({ metaKey: true }, false)).toBe('mass');
    expect(resolveRowClickAction({ ctrlKey: true }, false)).toBe('mass');
  });

  it('range-selects on Shift-click and select-all-below on Alt+Shift-click', () => {
    expect(resolveRowClickAction({ shiftKey: true }, false)).toBe('range');
    expect(resolveRowClickAction({ shiftKey: true, altKey: true }, false)).toBe('selectAllBelow');
  });

  it('treats Alt alone as a plain click', () => {
    expect(resolveRowClickAction({ altKey: true }, false)).toBe('open');
  });

  it('bulk-selects on a plain click while Select mode is on', () => {
    expect(resolveRowClickAction({}, true)).toBe('mass');
    expect(resolveRowClickAction(undefined, true)).toBe('mass');
  });

  it('keeps modifier precedence over Select mode', () => {
    expect(resolveRowClickAction({ shiftKey: true }, true)).toBe('range');
    expect(resolveRowClickAction({ metaKey: true }, true)).toBe('mass');
  });

  // native2: first plain click after scrolling bulk-selected because the
  // mouse event carried a stale modifier from an earlier swallowed Cmd
  // shortcut. Tracked key state (resynced per key event) says the
  // modifier is physically up, and a scroll intervened: drop it.
  it('opens a plain click whose stale modifier is contradicted after scroll', () => {
    const stale = {
      tracked: { metaKey: false, ctrlKey: false, shiftKey: false, altKey: false },
      staleAfterScroll: true,
    };
    expect(resolveRowClickAction({ metaKey: true }, false, stale)).toBe('open');
    expect(resolveRowClickAction({ ctrlKey: true }, false, stale)).toBe('open');
    expect(resolveRowClickAction({ shiftKey: true }, false, stale)).toBe('open');
    expect(resolveRowClickAction({ shiftKey: true, altKey: true }, false, stale)).toBe('open');
  });

  it('still bulk-selects when the modifier is physically held (tracked down)', () => {
    const held = {
      tracked: { metaKey: true, ctrlKey: false, shiftKey: false, altKey: false },
      staleAfterScroll: true,
    };
    expect(resolveRowClickAction({ metaKey: true }, false, held)).toBe('mass');
    const shiftHeld = {
      tracked: { metaKey: false, ctrlKey: false, shiftKey: true, altKey: false },
      staleAfterScroll: true,
    };
    expect(resolveRowClickAction({ shiftKey: true }, false, shiftHeld)).toBe('range');
  });

  it('trusts event modifiers with no scroll since, or no tracked state yet', () => {
    const upNoScroll = {
      tracked: { metaKey: false, ctrlKey: false, shiftKey: false, altKey: false },
      staleAfterScroll: false,
    };
    expect(resolveRowClickAction({ metaKey: true }, false, upNoScroll)).toBe('mass');
    expect(
      resolveRowClickAction({ metaKey: true }, false, { tracked: null, staleAfterScroll: true }),
    ).toBe('mass');
  });

  it('keeps Select-mode behavior under the guard (plain click still selects)', () => {
    const stale = {
      tracked: { metaKey: false, ctrlKey: false, shiftKey: false, altKey: false },
      staleAfterScroll: true,
    };
    expect(resolveRowClickAction({}, true, stale)).toBe('mass');
    expect(resolveRowClickAction(undefined, true, stale)).toBe('mass');
    expect(resolveRowClickAction({}, false, stale)).toBe('open');
  });
});
