import type { Attachment } from '@/types';

/** Attachment metadata plus the message whose on-demand body fetch owns it. */
export type ThreadAttachment = Attachment & { messageId: string };

type AttachmentCandidate = Pick<Attachment, 'filename' | 'size' | 'body'> & {
  attachmentId?: string | null;
};

/**
 * Finds the full attachment (including its base64 body) in the list returned by
 * `mail.getMessageAttachments` for one message. `mail.get` only ships metadata,
 * so matching falls back to filename + size when an older payload lacks ids.
 */
export function findAttachmentWithBody<T extends AttachmentCandidate>(
  candidates: readonly T[],
  wanted: AttachmentCandidate,
): T | undefined {
  const withBody = candidates.filter((candidate) => !!candidate.body);
  if (wanted.attachmentId) {
    const byId = withBody.find((candidate) => candidate.attachmentId === wanted.attachmentId);
    if (byId) return byId;
  }
  const byNameSize = withBody.find(
    (candidate) => candidate.filename === wanted.filename && candidate.size === wanted.size,
  );
  if (byNameSize) return byNameSize;
  return withBody.find((candidate) => candidate.filename === wanted.filename);
}

/**
 * Resolves an attachment's base64 body on demand. Bodies already present on the
 * object (e.g. from `mail.getMessageAttachments` or a legacy mock payload) are
 * used directly; metadata-only attachments call the loader for their message.
 */
export async function resolveAttachmentBody(
  load: (messageId: string) => Promise<readonly AttachmentCandidate[]>,
  messageId: string,
  attachment: AttachmentCandidate,
): Promise<string> {
  if (attachment.body) return attachment.body;
  const fetched = await load(messageId);
  const match = findAttachmentWithBody(fetched, attachment);
  if (!match?.body) {
    throw new Error(`Attachment body unavailable: ${attachment.filename}`);
  }
  return match.body;
}

export function decodeBase64ToBytes(base64: string): Uint8Array<ArrayBuffer> {
  const byteCharacters = atob(base64);
  const bytes = new Uint8Array(new ArrayBuffer(byteCharacters.length));
  for (let i = 0; i < byteCharacters.length; i++) {
    bytes[i] = byteCharacters.charCodeAt(i);
  }
  return bytes;
}
