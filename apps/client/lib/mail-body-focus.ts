/**
 * Focus-restore decision for the sandboxed email body iframe.
 *
 * The reader frame is opaque-origin + scriptless (T2), so the parent
 * cannot read a text selection made inside it. The only signal that
 * survives in the parent is pointer movement on the iframe element:
 * a plain click (pointerup within a few px of pointerdown) cannot
 * have created a selection, so focus may safely return to the parent
 * document where the thread hotkeys listen. A drag (larger movement)
 * likely selected text, whose Cmd+C must keep working from inside
 * the frame, so focus stays there until the next plain click.
 */
export interface PointerPoint {
  x: number;
  y: number;
}

/** Movement (px, chebyshev) above which a press counts as a drag. */
export const MAX_BODY_CLICK_DRAG_PX = 8;

export function isPlainBodyClick(
  down: PointerPoint | null | undefined,
  up: PointerPoint | null | undefined,
): boolean {
  if (!down || !up) return false;
  const dx = Math.abs(up.x - down.x);
  const dy = Math.abs(up.y - down.y);
  return Math.max(dx, dy) <= MAX_BODY_CLICK_DRAG_PX;
}

/**
 * Whether to move keyboard focus back to the parent after a body
 * press. `parentSelectionText` is the parent document's selection
 * (the frame's own selection is unreadable); a non-empty parent
 * selection also blocks the restore.
 */
export function shouldRestoreBodyFocus(
  down: PointerPoint | null | undefined,
  up: PointerPoint | null | undefined,
  parentSelectionText: string,
): boolean {
  if (parentSelectionText.length > 0) return false;
  return isPlainBodyClick(down, up);
}
