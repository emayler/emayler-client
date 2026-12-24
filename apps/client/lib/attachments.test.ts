import { describe, expect, it, vi } from 'vitest';
import {
  decodeBase64ToBytes,
  findAttachmentWithBody,
  resolveAttachmentBody,
} from './attachments';

const meta = {
  attachmentId: 'att-1',
  filename: 'report.pdf',
  mimeType: 'application/pdf',
  size: 12,
  body: '',
  headers: [],
};

const full = { ...meta, body: 'aGVsbG8=' };

describe('attachment body resolution', () => {
  it('uses an inline body when already present without calling the loader', async () => {
    const load = vi.fn();
    await expect(resolveAttachmentBody(load, 'msg-1', full)).resolves.toBe('aGVsbG8=');
    expect(load).not.toHaveBeenCalled();
  });

  it('fetches the message attachments on demand when mail.get sent an empty body', async () => {
    const load = vi.fn(async () => [full]);
    await expect(resolveAttachmentBody(load, 'msg-1', meta)).resolves.toBe('aGVsbG8=');
    expect(load).toHaveBeenCalledExactlyOnceWith('msg-1');
  });

  it('falls back to filename and size when ids are missing', async () => {
    const withoutId = { ...full, attachmentId: undefined };
    expect(findAttachmentWithBody([withoutId], meta)).toEqual(withoutId);
    expect(
      findAttachmentWithBody([{ ...full, attachmentId: 'other', size: 99 }, full], meta),
    ).toEqual(full);
  });

  it('rejects when the fetched attachment has no body', async () => {
    await expect(
      resolveAttachmentBody(async () => [{ ...full, body: '' }], 'msg-1', meta),
    ).rejects.toThrow(/Attachment body unavailable/);
  });

  it('decodes base64 bytes like the download/open paths expect', () => {
    expect(Array.from(decodeBase64ToBytes('aGVsbG8='))).toEqual([104, 101, 108, 108, 111]);
  });
});
