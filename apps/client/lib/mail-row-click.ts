/**
 * Decides what a click on a mail row does, from the modifiers on the
 * CURRENT click event plus the persistent Select toggle.
 *
 * The modifiers must come from the event itself, never from a long-lived
 * keyboard-state store: in WKWebView a Cmd-shortcut can swallow the
 * modifier's keyup, leaving a global "Meta is down" flag stuck on — every
 * later plain click then bulk-selected instead of opening the thread.
 * A click with no event at all (keyboard Enter/Space on a focused row)
 * carries no modifiers and opens, unless Select mode is on.
 *
 * Stuck-modifier residue (native2): the FIRST plain click right after
 * scrolling sometimes still reports a stale Cmd/Ctrl/Shift on the mouse
 * event (the swallowed shortcut keyup never resynced mouse-event flags),
 * bulk-selecting instead of opening. Guard: modifiers are dropped when
 * they are contradicted by physical key state resynced from key events
 * (trackedAllUp) AND the list scrolled since the last corroborated
 * modifier activity (staleAfterScroll). Physically held modifiers
 * (tracked down) and clicks with no scroll since (synthetic Cmd-clicks)
 * are trusted as before.
 */
export type RowClickModifiers = {
  metaKey?: boolean;
  ctrlKey?: boolean;
  shiftKey?: boolean;
  altKey?: boolean;
};

export type RowClickAction = 'open' | 'mass' | 'range' | 'selectAllBelow';

export type RowClickModifierState = {
  /**
   * Physical modifiers resynced from the latest key event (every
   * keydown/keyup overwrites it, so a swallowed keyup is corrected by
   * the next key press), or null when no key event has been seen yet.
   */
  tracked: RowClickModifiers | null;
  /** List scrolled after the last corroborated modifier activity. */
  staleAfterScroll: boolean;
};

const MODIFIER_KEYS = ['metaKey', 'ctrlKey', 'shiftKey', 'altKey'] as const;

/**
 * Event modifiers that survive the stuck-modifier guard. A modifier
 * counts when physically tracked down, or when there is no tracked
 * contradiction (unknown state, or no scroll since corroboration).
 */
export function effectiveRowClickModifiers(
  event: RowClickModifiers | null | undefined,
  state?: RowClickModifierState | null,
): RowClickModifiers {
  if (!event) return {};
  if (!state || !state.staleAfterScroll || !state.tracked) {
    return {
      metaKey: event.metaKey,
      ctrlKey: event.ctrlKey,
      shiftKey: event.shiftKey,
      altKey: event.altKey,
    };
  }
  const effective: RowClickModifiers = {};
  for (const key of MODIFIER_KEYS) {
    effective[key] = !!event[key] && !!state.tracked[key];
  }
  return effective;
}

export function resolveRowClickAction(
  event: RowClickModifiers | null | undefined,
  massSelect: boolean,
  state?: RowClickModifierState | null,
): RowClickAction {
  const modifiers = effectiveRowClickModifiers(event, state);
  if (modifiers.metaKey || modifiers.ctrlKey) return 'mass';
  if (modifiers.altKey && modifiers.shiftKey) return 'selectAllBelow';
  if (modifiers.shiftKey) return 'range';
  return massSelect ? 'mass' : 'open';
}
