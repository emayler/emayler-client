import { m } from '@/paraglide/messages';
import { invoke } from '@/lib/trpc-invoke';
import { useQuery } from '@tanstack/react-query';

type Summary = { accounts: number; drafts: number; sends: number };

export function useRemovalSummary(enabled: boolean, accountId: string | null = null) {
  return useQuery({
    queryKey: ['removal-summary', accountId],
    enabled,
    staleTime: 0,
    gcTime: 0,
    queryFn: () => invoke<Summary>('trpc_invoke', {
      path: 'connections.removalSummary', input: { accountId },
    }),
  });
}

export function RemovalSummary({ summary }: { summary: ReturnType<typeof useRemovalSummary> }) {
  if (summary.isError) return <p role="alert">{m['common.app.localMailFailed']()} <button type="button" className="underline" onClick={() => void summary.refetch()}>{m['common.actions.retry']()}</button></p>;
  if (summary.isFetching || !summary.data) return <p role="status">{m['common.app.checkingLocal']()}</p>;
  const { accounts, drafts, sends } = summary.data;
  return <div className="space-y-1 text-sm" role="status">
    <p>{m['common.app.removalCounts']({ accounts, drafts, sends })}</p>
    {(drafts > 0 || sends > 0) && <p>{m['common.app.removalWarning']()}</p>}
  </div>;
}
