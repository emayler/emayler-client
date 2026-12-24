type ThreadListInput = {
  folder?: string;
  q?: string;
  labelIds?: readonly string[];
  connectionId?: string;
};

type QueryKeyLike = readonly unknown[];

function readThreadListInput(queryKey: QueryKeyLike): ThreadListInput | null {
  const options = queryKey[1];
  if (!options || typeof options !== 'object') return null;
  const input = (options as { input?: unknown }).input;
  if (!input || typeof input !== 'object') return null;
  return input as ThreadListInput;
}

const sameLabels = (a: readonly string[] = [], b: readonly string[] = []) => {
  if (a.length !== b.length) return false;
  const sortedA = [...a].sort();
  const sortedB = [...b].sort();
  return sortedA.every((label, index) => label === sortedB[index]);
};

/**
 * Keep the previous infinite-list page only while paging/searching within the
 * same folder, label filter, and account. Switching folders, labels, or
 * accounts must show the new query's loading state instead of the previous
 * query's rows.
 */
export function shouldKeepPreviousThreadData(
  previousQueryKey: QueryKeyLike | undefined,
  next: { folder?: string; labelIds?: readonly string[]; connectionId?: string },
) {
  if (!previousQueryKey) return false;
  const previous = readThreadListInput(previousQueryKey);
  if (!previous) return false;
  if ((previous.folder ?? undefined) !== (next.folder ?? undefined)) return false;
  if ((previous.connectionId ?? '') !== (next.connectionId ?? '')) return false;
  return sameLabels(previous.labelIds, next.labelIds);
}
