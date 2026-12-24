import type { ThreadListSummary } from '@emayl/contract';
import type { InfiniteData } from '@tanstack/react-query';

/**
 * Direct cache patches for settled optimistic actions.
 *
 * Previously every settled action invalidated the whole listThreads infinite
 * query, which refetches every loaded page sequentially over IPC (a deep list
 * made each star/archive/shortcut-triggered refresh N round trips) even
 * though the optimistic layer had already painted the result. Instead, the
 * settle path now applies the same change to the cached list summaries
 * (pure transforms below, unit-tested) and only invalidates the per-thread
 * detail (open thread) plus counts. Folder-membership changes remove the
 * thread from cached folder lists; destination lists are inactive caches
 * that refetch on next mount (`refetchOnMount: true` in useThreads), and
 * server sync events continue to invalidate lists authoritatively.
 *
 * All helpers preserve object identity when nothing changes so untouched
 * pages/items keep their refs (row memoization and structural sharing).
 */

type Summary = ThreadListSummary;
type Labels = Summary['labels'];
type Tags = Summary['latest']['tags'];

const STARRED_LABEL = { id: 'STARRED', name: 'STARRED' } as const;
const IMPORTANT_TAG: Tags[number] = { id: 'IMPORTANT', name: 'IMPORTANT', type: 'system' };

export function withStarred(summary: Summary, starred: boolean): Summary {
  const has = summary.labels.some((label) => label.id === STARRED_LABEL.id);
  if (has === starred) return summary;
  const labels: Labels = starred
    ? [...summary.labels, STARRED_LABEL]
    : summary.labels.filter((label) => label.id !== STARRED_LABEL.id);
  return { ...summary, labels };
}

export function withImportant(summary: Summary, important: boolean): Summary {
  const has = summary.latest.tags.some((tag) => tag.name === IMPORTANT_TAG.name);
  if (has === important) return summary;
  const tags: Tags = important
    ? [...summary.latest.tags, IMPORTANT_TAG]
    : summary.latest.tags.filter((tag) => tag.name !== IMPORTANT_TAG.name);
  return { ...summary, latest: { ...summary.latest, tags } };
}

export function withRead(summary: Summary, read: boolean): Summary {
  if (summary.hasUnread === !read) return summary;
  return {
    ...summary,
    hasUnread: !read,
    latest:
      summary.latest.unread === !read ? summary.latest : { ...summary.latest, unread: !read },
  };
}

export function withLabel(summary: Summary, labelId: string, add: boolean): Summary {
  const has = summary.labels.some((label) => label.id === labelId);
  if (has === add) return summary;
  const labels: Labels = add
    ? [...summary.labels, { id: labelId, name: labelId }]
    : summary.labels.filter((label) => label.id !== labelId);
  return { ...summary, labels };
}

export interface ThreadListPageLike {
  threads: { id: string; summary?: Summary | null }[];
  [key: string]: unknown;
}

export type ThreadListInfiniteData = InfiniteData<ThreadListPageLike, unknown>;

/** Remove threads from every cached page; same ref when nothing matches. */
export function removeThreadsFromPages(
  data: ThreadListInfiniteData | undefined,
  ids: ReadonlySet<string>,
): ThreadListInfiniteData | undefined {
  if (!data) return data;
  let changed = false;
  const pages = data.pages.map((page) => {
    if (!page.threads.some((thread) => ids.has(thread.id))) return page;
    changed = true;
    return { ...page, threads: page.threads.filter((thread) => !ids.has(thread.id)) };
  });
  return changed ? { ...data, pages } : data;
}

/** Patch summaries of the listed threads in every cached page, preserving identity elsewhere. */
export function patchThreadSummaries(
  data: ThreadListInfiniteData | undefined,
  ids: ReadonlySet<string>,
  patch: (summary: Summary) => Summary,
): ThreadListInfiniteData | undefined {
  if (!data) return data;
  let changed = false;
  const pages = data.pages.map((page) => {
    let pageChanged = false;
    const threads = page.threads.map((thread) => {
      if (!ids.has(thread.id) || !thread.summary) return thread;
      const summary = patch(thread.summary);
      if (summary === thread.summary) return thread;
      pageChanged = true;
      return { ...thread, summary };
    });
    if (!pageChanged) return page;
    changed = true;
    return { ...page, threads };
  });
  return changed ? { ...data, pages } : data;
}
