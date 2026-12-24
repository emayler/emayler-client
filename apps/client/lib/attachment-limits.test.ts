import { describe, expect, it } from 'vitest';
import { maxAttachmentBytes, splitByLimit, totalAttachmentBytes } from './attachment-limits';

const MB = 1024 * 1024;

describe('attachment limits', () => {
  it('uses the sender provider, case-insensitively, with a conservative default', () => {
    expect(maxAttachmentBytes('a@Gmail.com')).toBe(Math.floor(25 * MB * 0.72));
    expect(maxAttachmentBytes('a@outlook.com')).toBe(Math.floor(20 * MB * 0.72));
    expect(maxAttachmentBytes('a@example.org')).toBe(Math.floor(20 * MB * 0.72));
    expect(maxAttachmentBytes(undefined)).toBe(Math.floor(20 * MB * 0.72));
  });

  it('totals sizes', () => {
    expect(totalAttachmentBytes([{ size: 1 }, { size: 2 }])).toBe(3);
    expect(totalAttachmentBytes([])).toBe(0);
  });

  it('accepts files up to the limit and rejects the one that crosses it', () => {
    const r = splitByLimit([{ size: 6 }], [{ size: 3 }, { size: 3 }, { size: 1 }], 10);
    expect(r.fits).toEqual([{ size: 3 }, { size: 1 }]);
    expect(r.rejected).toEqual([{ size: 3 }]);
    expect(r.total).toBe(13);
  });

  it('allows exactly the limit', () => {
    expect(splitByLimit([], [{ size: 10 }], 10).rejected).toEqual([]);
    expect(splitByLimit([], [{ size: 11 }], 10).rejected).toHaveLength(1);
  });
});
