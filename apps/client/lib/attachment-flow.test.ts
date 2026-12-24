import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

async function loadTransport() {
  vi.resetModules();
  const mod = await import('./mock-mail-server');
  return mod.mockTrpcTransport;
}

describe('mock attachment boundary matches mail.get/getMessageAttachments', () => {
  beforeEach(() => vi.resetModules());
  afterEach(() => vi.resetModules());

  it('omits attachment bodies and processedHtml from mail.get but serves them on demand', async () => {
    const transport = await loadTransport();
    const thread = (await transport('mail.get', { id: 'thread-design-review' })) as {
      messages: {
        id: string;
        processedHtml: string;
        decodedBody?: string;
        attachments?: { attachmentId: string; body: string }[];
      }[];
    };
    const message = thread.messages.find((m) => m.id === 'msg-design-1')!;
    expect(message.processedHtml).toBe('');
    expect(message.decodedBody).toContain('<p>');
    const attachment = (message.attachments ?? []).find(
      (a) => a.attachmentId === 'att-design-review',
    );
    expect(attachment?.body).toBe('');

    const full = (await transport('mail.getMessageAttachments', {
      messageId: 'msg-design-1',
    })) as { attachmentId: string; body: string }[];
    expect(full.find((a) => a.attachmentId === 'att-design-review')?.body).toBe('JVBERi0xLjQK');
  });

  it('keeps forwarded original attachment metadata on the sent message', async () => {
    const transport = await loadTransport();
    await transport('mail.send', {
      to: [{ email: 'bob@example.com' }],
      subject: 'Fwd: Design review: onboarding flow',
      message: '<p>forward</p>',
      threadId: 'thread-design-review',
      forwardAttachments: [{ filename: 'onboarding-review.pdf', size: 184320 }],
    });
    const thread = (await transport('mail.get', { id: 'thread-design-review' })) as {
      messages: {
        subject: string;
        attachments?: { filename: string; size: number; mimeType: string }[];
      }[];
    };
    const sent = [...thread.messages].reverse().find((m) => m.subject.startsWith('Fwd:'))!;
    expect(sent.attachments).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          filename: 'onboarding-review.pdf',
          size: 184320,
          mimeType: 'application/pdf',
        }),
      ]),
    );
  });
});
