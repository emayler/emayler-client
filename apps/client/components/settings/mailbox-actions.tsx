import { m } from '@/paraglide/messages';
import { invoke } from '@/lib/trpc-invoke';
import { useQuery, useMutation, useQueryClient } from '@tanstack/react-query';
import { toast } from 'sonner';
import { Button } from '@/components/ui/button';
import { Dialog, DialogClose, DialogContent, DialogDescription, DialogHeader, DialogTitle, DialogTrigger } from '@/components/ui/dialog';
import { getLocale } from '@/paraglide/runtime';
import { useState } from 'react';
import { primaryButton, subtleButton } from './settings-ui';

export type Details = { volume?: [number,number]; host: string; oauth: boolean; shared?: string[]; name?: string; color?: string; active: boolean; status: string; lastSync?: number };
export function useMailboxDetails() {
  return useQuery({
    queryKey: ['mailbox-details'],
    queryFn: () => invoke<Record<string, Details>>('trpc_invoke', { path: 'connections.details' }),
    staleTime: 0, gcTime: 0,
  });
}

export function SyncButton({ id }: { id: string }) {
  const cache = useQueryClient();
  const sync = useMutation({
    mutationFn: () => invoke<{complete: boolean}>('trpc_invoke', {path:'connections.syncNow',input:{accountId:id}}),
    onSuccess: ({complete}) => {
      toast.success(complete ? m['pages.settings.ui.syncUpToDate']() : m['pages.settings.ui.syncBackground']());
      void cache.invalidateQueries({queryKey:['mailbox-details']});
    },
    onError: () => toast.error(m['common.outbox.errorNetwork']()),
  });
  return <Button type="button" variant="ghost" className={subtleButton} disabled={sync.isPending}
    onClick={() => sync.mutate()}>{sync.isPending ? m['pages.settings.ui.syncing']() : m['pages.settings.ui.syncNow']()}</Button>;
}

export type StorageUsage = { messages: number; mailBytes: number; cacheBytes: number; indexBytes: number; localBytes: number; totalBytes: number; clearableBytes: number };
export function useStorageUsage() {
  return useQuery({
    queryKey: ['storage-usage'],
    queryFn: () => invoke<Record<string, StorageUsage>>('trpc_invoke', { path: 'connections.storage' }),
    staleTime: 30_000,
  });
}

/** Locale-aware byte size with the unit that fits (KB, MB, GB). */
export function formatBytes(bytes: number) {
  const units = ['byte', 'kilobyte', 'megabyte', 'gigabyte'] as const;
  let value = Math.max(0, bytes), unit = 0;
  while (value >= 1024 && unit < units.length - 1) { value /= 1024; unit++; }
  return new Intl.NumberFormat(getLocale(), { style: 'unit', unit: units[unit], unitDisplay: 'short', maximumFractionDigits: unit < 2 ? 0 : 1 }).format(value);
}

export function ClearCacheButton({ id, clearable }: { id: string; clearable: number }) {
  const cache = useQueryClient();
  const [open, setOpen] = useState(false);
  const clear = useMutation({
    mutationFn: () => invoke<{ freedBytes: number }>('trpc_invoke', { path: 'connections.clearCache', input: { accountId: id } }),
    onSuccess: ({ freedBytes }) => {
      toast.success(m['pages.settings.connections.card.clearCacheDone']({ size: formatBytes(freedBytes) }));
      void cache.invalidateQueries({ queryKey: ['storage-usage'] });
      setOpen(false);
    },
    onError: () => toast.error(m['pages.settings.connections.card.clearCacheFailed']()),
  });
  return (
    <Dialog open={open} onOpenChange={(next) => { if (!clear.isPending) setOpen(next); }}>
      <DialogTrigger asChild>
        <Button type="button" variant="ghost" className={subtleButton} disabled={clearable <= 0}>
          {m['pages.settings.connections.card.clearCache']()}
        </Button>
      </DialogTrigger>
      <DialogContent className="rounded-2xl">
        <DialogHeader>
          <DialogTitle className="text-[15px]">{m['pages.settings.connections.card.clearCacheTitle']()}</DialogTitle>
          <DialogDescription className="text-sm">
            {m['pages.settings.connections.card.clearCacheDescription']({ size: formatBytes(clearable) })}
          </DialogDescription>
        </DialogHeader>
        <div className="flex justify-end gap-2">
          <DialogClose asChild>
            <Button variant="ghost" className={subtleButton}>{m['pages.settings.connections.cancel']()}</Button>
          </DialogClose>
          <Button className={primaryButton} disabled={clear.isPending} onClick={() => clear.mutate()}>
            {m['pages.settings.connections.card.clearCache']()}
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}
