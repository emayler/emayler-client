import { parseAddressList } from './reply';

/**
 * Tolerant draft-recipient parsing.
 *
 * The contract shape is `string[]` (ParsedDraft to/cc/bcc), but older
 * stored rows and the server-draft projection once arrived as a single
 * comma-joined string ("a@x, B <b@x>"). Calling `.map` on that string
 * crashed draft open ("a?.to?.map is not a function"), and indexing it
 * (`to[0]`) silently yielded the first CHARACTER. Normalize every
 * shape to bare emails at the boundary so old rows still open.
 */
export type DraftAddressInput =
  | string
  | readonly (string | { email?: string | null })[]
  | null
  | undefined;

const emailsFromString = (value: string): string[] => {
  const parsed = parseAddressList(value).map((sender) => sender.email).filter(Boolean);
  if (parsed.length > 0) return parsed;
  // No valid address parsed (e.g. a partially typed recipient): keep the
  // trimmed comma pieces rather than dropping the user's text.
  return value
    .split(',')
    .map((part) => part.trim().replace(/[<>]/g, '').trim())
    .filter(Boolean);
};

/** Normalize any draft recipient field to a flat list of bare emails. */
export function normalizeDraftAddresses(value: DraftAddressInput): string[] {
  if (!value) return [];
  if (typeof value === 'string') return emailsFromString(value);
  return value.flatMap((entry) => {
    if (typeof entry === 'string') return emailsFromString(entry);
    if (entry && typeof entry.email === 'string' && entry.email.trim()) {
      return [entry.email.trim()];
    }
    return [];
  });
}

/**
 * Coerce a wire draft's to/cc/bcc to arrays. Other fields pass through
 * untouched; a non-object input is returned as-is (callers already
 * branch on undefined while loading). The input type is preserved so
 * callers keep their contract typing; the fields are arrays at runtime.
 */
export function normalizeParsedDraft<T>(draft: T): T {
  if (!draft || typeof draft !== 'object') return draft;
  const record = draft as Record<string, unknown>;
  return {
    ...record,
    to: normalizeDraftAddresses(record.to as DraftAddressInput),
    cc: normalizeDraftAddresses(record.cc as DraftAddressInput),
    bcc: normalizeDraftAddresses(record.bcc as DraftAddressInput),
  } as T;
}
