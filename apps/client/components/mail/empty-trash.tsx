import { useMutation, useQueryClient } from '@tanstack/react-query';
import { useQueryState } from 'nuqs';
import { useState } from 'react';
import { toast } from 'sonner';
import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogTitle } from '@/components/ui/dialog';
import { useThreads } from '@/hooks/use-threads';
import { m } from '@/paraglide/messages';
import { useTRPC } from '@/providers/query-provider';

export function EmptyTrash() {
  const trpc = useTRPC();
  const queryClient = useQueryClient();
  const [, items] = useThreads();
  const [, setThreadId] = useQueryState('threadId');
  const [asking, setAsking] = useState(false);
  const empty = useMutation(
    trpc.mail.emptyTrash.mutationOptions({
      onSuccess: ({ count }) => {
        setAsking(false);
        void setThreadId(null);
        toast.success(
          count === 1
            ? m['common.toasts.deletedForever']()
            : m['common.toasts.deletedForeverMany']({ count }),
        );
      },
      onError: () => toast.error(m['common.actions.failedToDeleteMail']()),
      onSettled: () => {
        void queryClient.invalidateQueries({ queryKey: trpc.mail.listThreads.infiniteQueryKey() });
        void queryClient.invalidateQueries({ queryKey: trpc.mail.count.queryKey() });
      },
    }),
  );
  if (!items.length) return null;
  return (
    <>
      <Button variant="secondary" size="sm" className="mt-3" onClick={() => setAsking(true)}>
        {m['common.mail.emptyTrash']()}
      </Button>
      <Dialog open={asking} onOpenChange={(open) => !empty.isPending && setAsking(open)}>
        <DialogContent className="max-w-sm">
          <DialogTitle>{m['common.mail.emptyTrash']()}</DialogTitle>
          <DialogDescription className="mt-2">{m['common.mail.emptyTrashBody']()}</DialogDescription>
          <DialogFooter className="mt-6 flex-row justify-end">
            <Button variant="ghost" disabled={empty.isPending} onClick={() => setAsking(false)}>
              {m['common.actions.cancel']()}
            </Button>
            <Button variant="destructive" disabled={empty.isPending} onClick={() => empty.mutate()}>
              {m['common.mail.emptyTrash']()}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}
