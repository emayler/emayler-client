import { describe, expect, it } from 'vitest';
import type { ThreadListSummary } from '@emayl/contract';
import {
  patchThreadSummaries,
  type ThreadListInfiniteData,
  removeThreadsFromPages,
  withImportant,
  withLabel,
  withRead,
  withStarred,
} from './thread-cache-patch';

function summary(overrides: Partial<ThreadListSummary> = {}): ThreadListSummary {
  return {
    latest: {
      id: 'm1',
      title: '',
      subject: 'Hi',
      tags: [],
      sender: { email: 'a@example.com' },
      to: [],
      cc: [],
      bcc: [],
      tls: false,
      receivedOn: '2026-01-01T00:00:00Z',
      unread: true,
      body: '',
      processedHtml: '',
      blobUrl: '',
      isDraft: false,
    },
    labels: [{ id: 'INBOX', name: 'INBOX' }],
    hasUnread: true,
    totalReplies: 1,
    hasDraft: false,
    isGroupThread: false,
    ...overrides,
  } as ThreadListSummary;
}

describe('summary patches', () => {
  it('toggles STARRED label and is a no-op (same ref) when already set', () => {
    const s = summary();
    const starred = withStarred(s, true);
    expect(starred).not.toBe(s);
    expect(starred.labels.map((l) => l.id)).toEqual(['INBOX', 'STARRED']);
    expect(withStarred(starred, true)).toBe(starred);
    expect(withStarred(starred, false).labels.map((l) => l.id)).toEqual(['INBOX']);
    expect(withStarred(s, false)).toBe(s);
  });

  it('toggles IMPORTANT tag on latest without mutating the original', () => {
    const s = summary();
    const marked = withImportant(s, true);
    expect(marked.latest.tags).toEqual([{ id: 'IMPORTANT', name: 'IMPORTANT', type: 'system' }]);
    expect(s.latest.tags).toEqual([]);
    expect(withImportant(marked, true)).toBe(marked);
    expect(withImportant(marked, false).latest.tags).toEqual([]);
  });

  it('flips hasUnread/latest.unread for read state', () => {
    const s = summary();
    const read = withRead(s, true);
    expect(read.hasUnread).toBe(false);
    expect(read.latest.unread).toBe(false);
    expect(withRead(read, true)).toBe(read);
    expect(withRead(read, false).hasUnread).toBe(true);
  });

  it('adds/removes arbitrary labels by id', () => {
    const s = summary();
    const labelled = withLabel(s, 'label-9', true);
    expect(labelled.labels.map((l) => l.id)).toContain('label-9');
    expect(withLabel(labelled, 'label-9', true)).toBe(labelled);
    expect(withLabel(labelled, 'label-9', false).labels.map((l) => l.id)).toEqual(['INBOX']);
  });
});

describe('page transforms', () => {
  const data: ThreadListInfiniteData = {
    pages: [
      {
        threads: [
          { id: 't1', summary: summary() },
          { id: 't2', summary: summary() },
        ],
        nextPageToken: 'p2',
      },
      { threads: [{ id: 't3' }], nextPageToken: null },
    ],
    pageParams: ['', 'p2'],
  };

  it('removes threads across pages and preserves untouched page refs', () => {
    const next = removeThreadsFromPages(data, new Set(['t1', 't3']));
    expect(next!.pages[0].threads.map((t) => t.id)).toEqual(['t2']);
    expect(next!.pages[1].threads).toEqual([]);
    expect(next!.pageParams).toBe(data.pageParams);
    expect(removeThreadsFromPages(data, new Set(['nope']))).toBe(data);
    expect(removeThreadsFromPages(undefined, new Set(['t1']))).toBeUndefined();
  });

  it('patches only listed summaries, keeping other item refs identical', () => {
    const next = patchThreadSummaries(data, new Set(['t2']), (s) => withStarred(s, true));
    expect(next).not.toBe(data);
    expect(next!.pages[0].threads[0]).toBe(data.pages[0].threads[0]);
    expect(next!.pages[0].threads[1].summary!.labels.map((l) => l.id)).toContain('STARRED');
    expect(next!.pages[1]).toBe(data.pages[1]);
    // No applicable summary (t3 has none) -> identical data ref.
    expect(patchThreadSummaries(data, new Set(['t3']), (s) => withStarred(s, true))).toBe(data);
  });
});
