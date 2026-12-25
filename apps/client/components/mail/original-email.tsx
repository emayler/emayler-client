import { Download } from 'lucide-react';
import { useState } from 'react';
import { toast } from 'sonner';
import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogTitle } from '@/components/ui/dialog';
import { originalBytes, saveOriginals } from '@/lib/original-email';
import { m } from '@/paraglide/messages';
import { useTRPCClient } from '@/providers/query-provider';

type Message = { id: string; subject: string; receivedOn: string };
/** Enough to read every header; a photo further down is only noise on screen. */
const SHOWN = 200_000;

/** Shows a message exactly as it arrived, or saves one or more as a file. */
export function useOriginalEmail() {
  const client = useTRPCClient();
  const [open, setOpen] = useState<{ message: Message; raw: string } | null>(null);
  const load = async (message: Message) => {
    const { raw } = await client.mail.getOriginal.query({ messageId: message.id });
    if (!raw) throw new Error('No original');
    return { raw, date: new Date(message.receivedOn) };
  };
  const guard = async (run: () => Promise<void>) => {
    try {
      await run();
    } catch {
      toast.error(m['common.mail.originalGone']());
    }
  };
  return {
    show: (message: Message) => guard(async () => setOpen({ message, raw: (await load(message)).raw })),
    save: (subject: string, messages: Message[]) =>
      guard(async () => {
        const all = [];
        for (const message of messages) all.push(await load(message));
        saveOriginals(subject, all);
      }),
    dialog: open && (
      <Dialog open onOpenChange={(next) => !next && setOpen(null)}>
        <DialogContent aria-describedby={undefined} className="flex max-h-[80vh] max-w-3xl flex-col">
          <DialogTitle>{m['common.mail.showOriginal']()}</DialogTitle>
          <pre className="bg-muted mt-4 min-h-0 flex-1 overflow-auto rounded-xl p-4 font-mono text-sm [overflow-wrap:anywhere] whitespace-pre-wrap select-text" tabIndex={0}>
            {new TextDecoder().decode(originalBytes(open.raw).slice(0, SHOWN))}
            {open.raw.length > (SHOWN * 4) / 3 && '…'}
          </pre>
          <div className="mt-4 flex justify-end">
            <Button onClick={() => saveOriginals(open.message.subject, [{ raw: open.raw, date: new Date(open.message.receivedOn) }])}>
              <Download strokeWidth={1.8} />
              {m['common.mail.saveEmail']()}
            </Button>
          </div>
        </DialogContent>
      </Dialog>
    ),
  };
}
