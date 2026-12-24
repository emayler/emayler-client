/**
 * Staged settings forms track edits as `{ field: newValue }`. Typing a value
 * and then putting the original back must not leave the form "dirty", so a
 * field only counts as changed while it differs from what is saved.
 */
export function changedFields(
  changes: Record<string, string>,
  saved: Record<string, string>,
): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [key, value] of Object.entries(changes)) {
    if (value !== (saved[key] ?? '')) out[key] = value;
  }
  return out;
}

export function isDirty(changes: Record<string, string>, saved: Record<string, string>): boolean {
  return Object.keys(changedFields(changes, saved)).length > 0;
}

/** Shallow equality for flat preference objects (mail appearance). */
export function sameValues<T extends object>(a: T, b: T): boolean {
  const left = a as Record<string, unknown>;
  const right = b as Record<string, unknown>;
  const keys = new Set([...Object.keys(left), ...Object.keys(right)]);
  for (const key of keys) if (left[key] !== right[key]) return false;
  return true;
}

/**
 * After a save, drop only the staged fields that still hold the submitted value.
 * Anything typed while the save was in flight stays staged.
 */
export function withoutSubmitted(
  changes: Record<string, string>,
  submitted: Record<string, string>,
): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [key, value] of Object.entries(changes)) {
    if (!(key in submitted) || submitted[key] !== value) out[key] = value;
  }
  return out;
}
