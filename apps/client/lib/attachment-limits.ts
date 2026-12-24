const MB = 1024 * 1024;

/** Message size limits (MB, as the provider counts the encoded message) by sender domain. */
const PROVIDER_LIMIT_MB: Record<string, number> = {
  'gmail.com': 25,
  'googlemail.com': 25,
  'yahoo.com': 25,
  'ymail.com': 25,
  'aol.com': 25,
  'outlook.com': 20,
  'hotmail.com': 20,
  'live.com': 20,
  'msn.com': 20,
  'icloud.com': 20,
  'me.com': 20,
  'mac.com': 20,
};
const DEFAULT_LIMIT_MB = 20;
/** Base64 plus MIME framing makes the sent message about a third larger than the files. */
const ENCODING_OVERHEAD = 0.72;

/** Largest total of raw attachment bytes that still fits the sender's provider limit. */
export function maxAttachmentBytes(fromEmail: string | null | undefined): number {
  const domain = (fromEmail ?? '').split('@').pop()?.trim().toLowerCase() ?? '';
  const limit = PROVIDER_LIMIT_MB[domain] ?? DEFAULT_LIMIT_MB;
  return Math.floor(limit * MB * ENCODING_OVERHEAD);
}

export function totalAttachmentBytes(files: readonly { size: number }[]): number {
  return files.reduce((sum, file) => sum + file.size, 0);
}

/**
 * Splits new files into those that still fit under the limit (in order) and
 * those that would push the total over it.
 */
export function splitByLimit<T extends { size: number }>(
  existing: readonly { size: number }[],
  incoming: readonly T[],
  limit: number,
): { fits: T[]; rejected: T[]; total: number } {
  let total = totalAttachmentBytes(existing);
  const fits: T[] = [];
  const rejected: T[] = [];
  for (const file of incoming) {
    if (total + file.size <= limit) {
      fits.push(file);
      total += file.size;
    } else {
      rejected.push(file);
    }
  }
  return { fits, rejected, total: total + rejected.reduce((s, f) => s + f.size, 0) };
}
