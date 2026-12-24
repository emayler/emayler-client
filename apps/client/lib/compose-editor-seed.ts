/**
 * Decision for seeding restored draft content into the compose editor.
 *
 * The editor is always created empty (exactly like a fresh compose);
 * restored content is filled in afterwards, once, and only while the
 * user has not typed anything yet. `seededValue` is the last value
 * that was seeded (or the value the editor was initially seeded with
 * by the caller), `nextValue` is the candidate restored content, and
 * `currentText` is the editor's current plain text.
 */
export function shouldSeedEditorContent(
  seededValue: string | null | undefined,
  nextValue: string | null | undefined,
  currentText: string | null | undefined,
): boolean {
  if (!nextValue) return false;
  if (seededValue === nextValue) return false;
  if (currentText && currentText.trim().length > 0) return false;
  return true;
}
