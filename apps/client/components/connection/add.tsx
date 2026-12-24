import { useEmayler } from './use-emayler';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from '../ui/dialog';
import { IMAP_PRESETS, getImapPresetById, type ImapPreset } from './imap-presets';
import {
  claimAddConnectionEvent,
  consumeAddConnectionRequest,
  OPEN_ADD_CONNECTION_EVENT,
  type AddConnectionRequest,
} from '@/lib/first-run';
import { useTRPC } from '@/providers/query-provider';
import { AtSign, Mail, Plus, UserPlus } from 'lucide-react';
import { useQuery } from '@tanstack/react-query';
import { ImapConnectionForm } from './imap-form';
import { useEffect, useState } from 'react';
import { m } from '@/paraglide/messages';
import { ICloud } from '../icons/icons';
import { Button } from '../ui/button';
import { cn } from '@/lib/utils';

const EmaylerIcon = ({ className }: { className?: string }) => (
  <AtSign className={className} aria-hidden="true" />
);

export const AddConnectionDialog = ({
  children,
  className,
  onOpenChange,
}: {
  children?: React.ReactNode;
  className?: string;
  onOpenChange?: (open: boolean) => void;
}) => {
  // Local client: no connection cap and no billing tiers.
  const canCreateConnection = true;
  const trpc = useTRPC();
  const { data: imapAvailability } = useQuery(trpc.connections.imap.enabled.queryOptions());
  // Shown unless the server explicitly reports IMAP as disabled (it enforces the flag too).
  const imapEnabled = imapAvailability?.enabled !== false;
  const oauth = useEmayler();
  const [open, setOpen] = useState(false);
  const [mode, setMode] = useState<'providers' | 'imap'>('providers');
  const [preset, setPreset] = useState<ImapPreset | undefined>();
  const presetIcons: Record<string, typeof ICloud> = { icloud: ICloud, emayler: EmaylerIcon };
  const openImap = (selected?: ImapPreset) => {
    setPreset(selected);
    setMode('imap');
  };

  // A requested preset (e.g. Emayler from the login page) opens its
  // IMAP form directly; a generic request opens the chooser.
  const openWithRequest = (request: AddConnectionRequest) => {
    const selected = request.presetId ? getImapPresetById(request.presetId) : undefined;
    setPreset(selected);
    setMode(selected ? 'imap' : 'providers');
    setOpen(true);
  };

  const handleOpenChange = (next: boolean) => {
    setOpen(next);
    if (!next) {
      setMode('providers');
      setPreset(undefined);
    }
    onOpenChange?.(next);
  };

  // Opened from the login page (it records a first-run request via
  // lib/first-run before navigating to the inbox) or by an in-page
  // 'emayl:open-add-connection' event. Only one mounted instance may
  // react: the stored flag is consumed atomically on mount, and each
  // dispatched event object can be claimed by a single handler.
  useEffect(() => {
    const pending = consumeAddConnectionRequest();
    if (pending) openWithRequest(pending);
    const onOpen = (event: Event) => {
      if (!claimAddConnectionEvent(event)) return;
      const pending = consumeAddConnectionRequest();
      if (pending) {
        openWithRequest(pending);
        return;
      }
      const detail = (event as CustomEvent<AddConnectionRequest | undefined>).detail;
      if (detail?.presetId) {
        openWithRequest(detail);
      } else {
        setOpen(true);
      }
    };
    window.addEventListener(OPEN_ADD_CONNECTION_EVENT, onOpen);
    return () => window.removeEventListener(OPEN_ADD_CONNECTION_EVENT, onOpen);
    // openWithRequest only sets this component's own state
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  return (
    <Dialog open={open} onOpenChange={handleOpenChange}>
      <DialogTrigger asChild>
        {children || (
          <Button
            size={'dropdownItem'}
            variant={'dropdownItem'}
            className={cn('w-full justify-start gap-2', className)}
          >
            <UserPlus size={16} strokeWidth={2} className="opacity-60" aria-hidden="true" />
            <p className="text-[13px] opacity-60">{m['pages.settings.connections.addEmail']()}</p>
          </Button>
        )}
      </DialogTrigger>
      <DialogContent className="max-h-[90vh] overflow-y-auto">
        <DialogHeader>
          <DialogTitle>
            {mode === 'imap'
              ? preset
                ? m['pages.settings.connections.imap.connectProvider']({ provider: preset.name })
                : m['pages.settings.connections.imap.title']()
              : m['pages.settings.connections.connectEmail']()}
          </DialogTitle>
          <DialogDescription>
            {mode === 'imap'
              ? m['pages.settings.connections.imap.description']()
              : m['pages.settings.connections.connectEmailDescription']()}
          </DialogDescription>
        </DialogHeader>
        {mode === 'imap' ? (
          <ImapConnectionForm
            key={preset?.id ?? 'custom'}
            preset={preset}
            onBack={() => {
              setMode('providers');
              setPreset(undefined);
            }}
            onDone={() => handleOpenChange(false)}
          />
        ) : (
          <div className="mt-4 grid grid-cols-1 gap-3 min-[420px]:grid-cols-2 sm:grid-cols-3 ">
            {oauth.problem && (
              <p role="alert" className="col-span-full">
                {oauth.problem}
              </p>
            )}
            <Button
              className="col-span-full h-12 text-[15px] font-semibold"
              disabled={oauth.waiting}
              onClick={() => void oauth.connect(undefined, () => handleOpenChange(false))}
            >
              {oauth.waiting ? oauth.status : m['pages.settings.connections.emayler.continue']()}
            </Button>
            {imapEnabled &&
              IMAP_PRESETS.map((item) => {
                const Icon = presetIcons[item.id] ?? Mail;
                return (
                  <div
                    key={item.id}
                  >
                    <Button
                      disabled={!canCreateConnection}
                      variant="outline"
                      className="bg-muted hover:bg-accent h-24 w-full flex-col items-center justify-center gap-2 rounded-2xl border-0"
                      aria-label={
                        item.id === 'emayler'
                          ? m['pages.settings.connections.emayler.passwordAria']()
                          : undefined
                      }
                      onClick={() => openImap(item)}
                    >
                      <Icon className="size-6!" />
                      <span className="block w-full min-w-0 text-center text-sm leading-tight break-words whitespace-normal">
                        {item.id === 'emayler'
                          ? m['pages.settings.connections.emayler.passwordPaid']()
                          : item.name}
                      </span>
                    </Button>
                  </div>
                );
              })}
            <div>
              {imapEnabled ? (
                <Button
                  disabled={!canCreateConnection}
                  variant="outline"
                  className="bg-muted hover:bg-accent h-24 w-full flex-col items-center justify-center gap-2 rounded-2xl border-0"
                  aria-label={m['pages.settings.connections.otherProviderAria']()}
                  onClick={() => openImap()}
                >
                  <Mail className="size-6!" />
                  <span className="block w-full min-w-0 text-center text-sm leading-tight break-words whitespace-normal">
                    {m['pages.settings.connections.otherProvider']()}
                  </span>
                </Button>
              ) : (
                <Button
                  variant="outline"
                  className="bg-muted hover:bg-accent h-24 w-full flex-col items-center justify-center gap-2 rounded-2xl border-0 border-dashed"
                >
                  <Plus className="h-12 w-12" />
                  <span className="block w-full min-w-0 text-center text-sm leading-tight break-words whitespace-normal">
                    {m['pages.settings.connections.moreComingSoon']()}
                  </span>
                </Button>
              )}
            </div>
          </div>
        )}
      </DialogContent>
    </Dialog>
  );
};
