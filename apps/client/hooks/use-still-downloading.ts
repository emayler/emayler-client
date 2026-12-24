import { useQuery } from '@tanstack/react-query';
import { useActiveConnection } from '@/hooks/use-connections';
import { stillDownloading } from '@/lib/still-downloading';
import { useTRPC } from '@/providers/query-provider';

/** True while a folder's first download runs, when an empty list only means "not here yet". */
export function useStillDownloading(folder: string | undefined): boolean {
  const trpc = useTRPC();
  const { data: connection } = useActiveConnection();
  const { data } = useQuery(
    trpc.mail.syncStatus.queryOptions(undefined, { enabled: Boolean(connection?.id), staleTime: Infinity }),
  );
  return stillDownloading(folder, data?.downloading);
}
