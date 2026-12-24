import { useTRPC } from '@/providers/query-provider';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { useCallback } from 'react';
import { useSession } from '@/lib/auth-client';

const ATTACHMENTS_STALE_MS = 1000 * 60 * 60;

export const useAttachments = (messageId: string) => {
  const { data: session } = useSession();
  const trpc = useTRPC();
  const AttachmentsQuery = useQuery(
    trpc.mail.getMessageAttachments.queryOptions(
      { messageId },
      { enabled: !!session?.user.id && !!messageId, staleTime: ATTACHMENTS_STALE_MS },
    ),
  );

  return AttachmentsQuery;
};

/**
 * Returns a callback that fetches one message's attachment bodies on demand
 * via the shared `mail.getMessageAttachments` query cache (used by event
 * handlers such as thread-attachment downloads, where a hook cannot run).
 */
export const useAttachmentLoader = () => {
  const trpc = useTRPC();
  const queryClient = useQueryClient();
  return useCallback(
    (messageId: string) =>
      queryClient.fetchQuery(
        trpc.mail.getMessageAttachments.queryOptions(
          { messageId },
          { staleTime: ATTACHMENTS_STALE_MS },
        ),
      ),
    [queryClient, trpc],
  );
};
