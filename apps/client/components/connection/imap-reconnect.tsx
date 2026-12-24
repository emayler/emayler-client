import { useEmayler } from './use-emayler';
import { Button } from '../ui/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from '../ui/dialog';
import { useTRPC } from '@/providers/query-provider';
import { useQuery } from '@tanstack/react-query';
import { ImapConnectionForm } from './imap-form';
import { Skeleton } from '../ui/skeleton';
import { m } from '@/paraglide/messages';
import { useState } from 'react';

/** Reconnect / edit dialog for an IMAP connection (prefilled with its saved settings). */
export function ImapReconnectDialog({
  connectionId,
  children,
  onDone,
}: {
  connectionId: string;
  children: React.ReactNode;
  onDone?: () => void;
}) {
  const [open, setOpen] = useState(false);
  const oauth = useEmayler();
  const trpc = useTRPC();
  const { data, isLoading } = useQuery(
    // staleTime 0 (native3): opening the dialog must show the SAVED
    // host/port/security, never a cached pre-edit copy (the form seeds
    // its state from this once, at mount).
    trpc.connections.imap.settings.queryOptions(
      { connectionId },
      { enabled: open, staleTime: 0 },
    ),
  );

  return (
    <Dialog open={open} onOpenChange={setOpen}>
      <DialogTrigger asChild>{children}</DialogTrigger>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{m['pages.settings.connections.imap.reconnectTitle']()}</DialogTitle>
          <DialogDescription>{data?.email}</DialogDescription>
        </DialogHeader>
        {isLoading || !data ? (
          <div className="space-y-2">
            <Skeleton className="h-10 w-full" />
            <Skeleton className="h-10 w-full" />
          </div>
        ) : data.authMethod === 'xoauth2' || data.imap.host === 'imap.emayler.com' ? (
          <>
            {oauth.problem && <p role="alert">{oauth.problem}</p>}
            <Button
              disabled={oauth.waiting}
              onClick={() =>
                void oauth.connect(data.email, () => {
                  setOpen(false);
                  onDone?.();
                })
              }
            >
              {oauth.waiting ? oauth.status : m['pages.settings.connections.emayler.reconnect']()}
            </Button>
            {data.authMethod !== 'xoauth2' && (
              <details>
                <summary>{m['pages.settings.connections.emayler.usePassword']()}</summary>
                <ImapConnectionForm
                  initial={data}
                  onDone={() => {
                    setOpen(false);
                    onDone?.();
                  }}
                />
              </details>
            )}
          </>
        ) : (
          <ImapConnectionForm
            initial={data}
            onDone={() => {
              setOpen(false);
              onDone?.();
            }}
          />
        )}
      </DialogContent>
    </Dialog>
  );
}
