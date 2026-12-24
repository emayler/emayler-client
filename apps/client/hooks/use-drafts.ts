import { useTRPC } from '@/providers/query-provider';
import { useQuery } from '@tanstack/react-query';
import { useSession } from '@/lib/auth-client';
import { normalizeParsedDraft } from '@/lib/draft-normalize';
import { isDraftDiscarded } from '@/lib/discarded-drafts';
import { draftAccountInput } from '@/lib/draft-account';
import { useMemo } from 'react';

/** Shared by the query and by intent prefetches, so a prefetched draft is reused as-is. */
export const DRAFT_STALE_MS = 1000 * 60 * 60;

export const useDraft = (id: string | null) => {
  const { data: session } = useSession();
  const trpc = useTRPC();
  const draftQuery = useQuery(
    trpc.drafts.get.queryOptions(
      // A draft restored by undo-send opens under the account it was sent from.
      { id: id!, ...draftAccountInput(id) },
      {
        // A draft the user just discarded no longer exists: never ask for it again.
        enabled: !!session?.user.id && !!id && !isDraftDiscarded(id),
        staleTime: DRAFT_STALE_MS,
      },
    ),
  );
  // Old stored rows can carry to/cc/bcc as one joined string (see
  // lib/draft-normalize.ts). Coerce once here so every consumer —
  // composer prefill, Drafts rows, reply resume — sees arrays.
  const data = useMemo(
    () => (draftQuery.data ? normalizeParsedDraft(draftQuery.data) : draftQuery.data),
    [draftQuery.data],
  );
  return { ...draftQuery, data };
};
