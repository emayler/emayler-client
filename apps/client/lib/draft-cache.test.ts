import { describe, expect, it } from 'vitest';
import { QueryClient } from '@tanstack/react-query';
import {
  removeDraftsFromThreadCache,
  upsertDraftInThreadCache,
  type SavedDraftSnapshot,
} from '@/lib/draft-cache';
import {
  createDraftLoadErrorGate,
  isDraftDiscarded,
  markDraftDiscarded,
  unmarkDraftDiscarded,
} from '@/lib/discarded-drafts';
import type { ParsedMessage } from '@/types';

const keys = { thread: ['mail', 'get', { id: 't1' }], forThread: ['drafts', 'forThread', { threadId: 't1' }] };

const message = (id: string, extra: Partial<ParsedMessage> = {}): ParsedMessage => ({
  id,
  title: 'Alice',
  subject: 'Hello',
  tags: [],
  sender: { email: 'alice@example.com' },
  to: [],
  cc: null,
  bcc: null,
  tls: false,
  receivedOn: '2026-12-01T10:00:00Z',
  unread: false,
  body: '',
  processedHtml: '',
  blobUrl: '',
  ...extra,
});

const snapshot = (extra: Partial<SavedDraftSnapshot> = {}): SavedDraftSnapshot => ({
  id: 'draft_1',
  threadId: 't1',
  subject: 'Re: Hello',
  to: ['alice@example.com'],
  html: '<p>hi</p>',
  fromEmail: 'me@example.com',
  receivedOn: '2026-12-02T10:00:00Z',
  ...extra,
});

const seeded = (messages: ParsedMessage[], refs: unknown[] = []) => {
  const queryClient = new QueryClient();
  queryClient.setQueryData(keys.thread, { messages, latest: messages[0], totalReplies: 1 });
  queryClient.setQueryData(keys.forThread, refs);
  return queryClient;
};

const threadMessages = (qc: QueryClient) =>
  (qc.getQueryData(keys.thread) as { messages: ParsedMessage[] }).messages;

describe('upsertDraftInThreadCache', () => {
  it('shows a just-saved draft in the thread and its draft ids immediately', () => {
    const qc = seeded([message('m1')]);
    upsertDraftInThreadCache(qc, keys, snapshot());
    const messages = threadMessages(qc);
    expect(messages.map((m) => m.id)).toEqual(['m1', 'draft_1']);
    expect(messages[1]).toMatchObject({
      isDraft: true,
      subject: 'Re: Hello',
      decodedBody: '<p>hi</p>',
      sender: { email: 'me@example.com' },
      to: [{ email: 'alice@example.com' }],
      cc: null,
    });
    expect(qc.getQueryData(keys.forThread)).toEqual([{ draftId: 'draft_1', messageId: 'draft_1' }]);
    const data = qc.getQueryData(keys.thread) as { latest: ParsedMessage; isLatestDraft: boolean };
    expect(data.latest.id).toBe('m1');
    expect(data.isLatestDraft).toBe(true);
  });

  it('updates the draft in place on later saves: still one card', () => {
    const qc = seeded([message('m1')]);
    upsertDraftInThreadCache(qc, keys, snapshot());
    upsertDraftInThreadCache(qc, keys, snapshot({ html: '<p>edited</p>' }));
    const messages = threadMessages(qc);
    expect(messages.filter((m) => m.isDraft)).toHaveLength(1);
    expect(messages[1]!.decodedBody).toBe('<p>edited</p>');
    expect(qc.getQueryData(keys.forThread)).toEqual([{ draftId: 'draft_1', messageId: 'draft_1' }]);
  });

  it('replaces the server copy the draft was opened from instead of adding a second card', () => {
    const qc = seeded(
      [message('m1'), message('srv-9', { isDraft: true, decodedBody: '<p>old</p>' })],
      [{ draftId: 'srv-9', messageId: 'srv-9' }],
    );
    upsertDraftInThreadCache(qc, keys, snapshot({ replacesId: 'srv-9' }));
    const messages = threadMessages(qc);
    expect(messages.map((m) => m.id)).toEqual(['m1', 'draft_1']);
    expect(qc.getQueryData(keys.forThread)).toEqual([
      { draftId: 'draft_1', messageId: 'draft_1' },
      { draftId: 'draft_1', messageId: 'srv-9' },
    ]);
  });

  it('keeps other drafts and never invents a thread that is not cached', () => {
    const qc = seeded([message('m1'), message('other', { isDraft: true })], [
      { draftId: 'other', messageId: 'other' },
    ]);
    upsertDraftInThreadCache(qc, keys, snapshot());
    expect(threadMessages(qc).map((m) => m.id)).toEqual(['m1', 'other', 'draft_1']);
    expect(qc.getQueryData(keys.forThread)).toEqual([
      { draftId: 'draft_1', messageId: 'draft_1' },
      { draftId: 'other', messageId: 'other' },
    ]);
    const empty = new QueryClient();
    upsertDraftInThreadCache(empty, keys, snapshot());
    expect(empty.getQueryData(keys.thread)).toBeUndefined();
    // The id map is seeded (the card must be actionable at once); callers refetch it.
    expect(empty.getQueryData(keys.forThread)).toEqual([{ draftId: 'draft_1', messageId: 'draft_1' }]);
  });
});

describe('removeDraftsFromThreadCache', () => {
  it('removes a discarded draft from the thread and the id map at once', () => {
    const qc = seeded(
      [message('m1'), message('draft_1', { isDraft: true })],
      [{ draftId: 'draft_1', messageId: 'draft_1' }],
    );
    removeDraftsFromThreadCache(qc, keys, ['draft_1']);
    expect(threadMessages(qc).map((m) => m.id)).toEqual(['m1']);
    expect(qc.getQueryData(keys.forThread)).toEqual([]);
    expect((qc.getQueryData(keys.thread) as { isLatestDraft: boolean }).isLatestDraft).toBe(false);
  });

  it('removes by either the local or the server id of a paired draft', () => {
    const qc = seeded(
      [message('m1'), message('srv-9', { isDraft: true })],
      [
        { draftId: 'draft_1', messageId: 'draft_1' },
        { draftId: 'draft_1', messageId: 'srv-9' },
      ],
    );
    removeDraftsFromThreadCache(qc, keys, ['draft_1']);
    expect(qc.getQueryData(keys.forThread)).toEqual([]);
    removeDraftsFromThreadCache(qc, keys, ['srv-9']);
    expect(threadMessages(qc).map((m) => m.id)).toEqual(['m1']);
  });

  it('never removes a real message that happens to share an id, and ignores unknown ids', () => {
    const qc = seeded([message('m1')]);
    const before = qc.getQueryData(keys.thread);
    removeDraftsFromThreadCache(qc, keys, ['m1', 'nope', '']);
    expect(qc.getQueryData(keys.thread)).toBe(before);
  });
});

describe('discarded drafts', () => {
  it('tracks discarded ids and can undo', () => {
    expect(isDraftDiscarded('d-x')).toBe(false);
    markDraftDiscarded('d-x');
    expect(isDraftDiscarded('d-x')).toBe(true);
    unmarkDraftDiscarded('d-x');
    expect(isDraftDiscarded('d-x')).toBe(false);
    markDraftDiscarded(null);
    expect(isDraftDiscarded(null)).toBe(false);
    expect(isDraftDiscarded('')).toBe(false);
  });
});

describe('createDraftLoadErrorGate', () => {
  it('lets one failure toast through per draft id', () => {
    const gate = createDraftLoadErrorGate();
    expect(gate('d-1')).toBe(true);
    expect(gate('d-1')).toBe(false);
    expect(gate('d-1')).toBe(false);
    expect(gate('d-2')).toBe(true);
  });

  it('stays silent for a discarded draft and when there is no id', () => {
    const gate = createDraftLoadErrorGate();
    markDraftDiscarded('d-gone');
    expect(gate('d-gone')).toBe(false);
    expect(gate(null)).toBe(false);
    expect(gate(undefined)).toBe(false);
    unmarkDraftDiscarded('d-gone');
    expect(gate('d-gone')).toBe(true);
  });
});
