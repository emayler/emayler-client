import { hashKey, type QueryClient, type QueryKey } from '@tanstack/react-query';

/**
 * Query keys refreshed after a draft is deleted (composer discard / thread discard).
 *
 * This is the same set a successful send invalidates, plus the draft detail:
 * the Drafts folder list (`lists` — `mail.listThreads`), the folder counts
 * behind the sidebar badge (`counts` — `mail.count`), the local drafts list
 * (`draftLists` — `drafts.list`) and cached draft payloads (`draftDetails` —
 * `drafts.get`). Without the list/count invalidations a discarded draft
 * lingered in the Drafts folder until a folder switch forced a refetch.
 *
 * The deleted draft itself is different: it no longer exists, so refetching its
 * `drafts.get` can only fail (and the composer still observing it used to toast
 * "Failed to load draft"). Those queries are removed from the cache instead.
 */
export interface DraftDeletedQueryKeys {
  /** Folder thread lists (`mail.listThreads` infinite key). */
  lists: QueryKey;
  /** Folder counts / sidebar badges (`mail.count`). */
  counts: QueryKey;
  /** Local drafts list (`drafts.list`). */
  draftLists: QueryKey;
  /** Cached draft payloads (`drafts.get`, prefix key); omit to leave them alone. */
  draftDetails?: QueryKey;
  /**
   * Drafts that were just deleted. Their `drafts.get` (and `drafts.forThread`, for
   * thread-less drafts whose row id is the draft id) queries are removed, and the
   * `draftDetails` invalidation skips them.
   */
  deleted?: {
    ids: readonly string[];
    detailKey: (id: string) => QueryKey;
    forThreadKey?: (id: string) => QueryKey;
  };
}

export function invalidateDraftDeletedQueries(
  queryClient: QueryClient,
  keys: DraftDeletedQueryKeys,
): Promise<void> {
  const gone = new Set<string>();
  for (const id of keys.deleted?.ids ?? []) {
    if (!id) continue;
    const queryKeys = [keys.deleted!.detailKey(id), keys.deleted!.forThreadKey?.(id)];
    for (const queryKey of queryKeys) {
      if (!queryKey) continue;
      gone.add(hashKey(queryKey));
      void queryClient.cancelQueries({ queryKey });
      queryClient.removeQueries({ queryKey });
    }
  }
  return Promise.all([
    queryClient.invalidateQueries({ queryKey: keys.lists }),
    queryClient.invalidateQueries({ queryKey: keys.counts }),
    queryClient.invalidateQueries({ queryKey: keys.draftLists }),
    ...(keys.draftDetails
      ? [
          queryClient.invalidateQueries({
            queryKey: keys.draftDetails,
            predicate: (query) => !gone.has(hashKey(query.queryKey)),
          }),
        ]
      : []),
  ]).then(() => undefined);
}
