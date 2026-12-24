import { useOpenComposer } from '@/lib/compose-dock';
import { prefetchComposer } from '@/components/mail/compose-dialog';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip';
import { SidebarTrigger } from '@/components/ui/sidebar';
import { useConfirmDeleteForever } from '@/lib/permanent-delete';
import { useOptimisticActions } from '@/hooks/use-optimistic-actions';
import { useLocation, useNavigate, useParams } from 'react-router';
import { navigationConfig } from '@/config/navigation';
import { Archive, ChevronDown, MailOpen, SquarePen, Star, Trash2, type LucideIcon } from 'lucide-react';
import { useMail } from '@/components/mail/use-mail';
import { Button } from '@/components/ui/button';
import { m } from '@/paraglide/messages';

/** Below the sidebar's width: the way to the folders, and which one this is. */
export function ZenNavigation() {
  return (
    <div className="flex min-w-0 shrink items-center gap-1 md:hidden">
      <SidebarTrigger />
      <ZenFolderSelect />
    </div>
  );
}

export function ZenBulkActions() {
  const [mail, setMail] = useMail();
  const { folder = 'inbox' } = useParams<{ folder: string }>();
  const {
    optimisticMarkAsRead,
    optimisticToggleStar,
    optimisticMoveThreadsTo,
    optimisticDeleteThreads,
    optimisticDeleteForever,
  } = useOptimisticActions();
  const confirmDeleteForever = useConfirmDeleteForever();
  const inBin = folder === 'bin';
  const actions: { label: string; icon: LucideIcon; run: () => boolean }[] = [
    {
      label: m['common.mail.markAsRead'](),
      icon: MailOpen,
      run: () => {
        optimisticMarkAsRead(mail.bulkSelected);
        return true;
      },
    },
    {
      label: m['common.mail.starAll'](),
      icon: Star,
      run: () => {
        optimisticToggleStar(mail.bulkSelected, true);
        return true;
      },
    },
    {
      label: m['common.mail.archive'](),
      icon: Archive,
      run: () => {
        optimisticMoveThreadsTo(mail.bulkSelected, folder, 'archive');
        return true;
      },
    },
    {
      label: inBin ? m['common.mail.deleteFromBin']() : m['common.mail.moveToBin'](),
      icon: Trash2,
      run: () => {
        if (!inBin) {
          optimisticDeleteThreads(mail.bulkSelected, folder);
          return true;
        }
        void confirmDeleteForever(mail.bulkSelected.length).then((accepted) => {
          if (!accepted) return;
          optimisticDeleteForever(mail.bulkSelected);
          setMail((previous) => ({ ...previous, bulkSelected: [] }));
        });
        return false;
      },
    },
  ];

  return (
    <div className="flex min-w-0 flex-1 items-center">
      <span className="mr-auto truncate pl-1 text-sm font-semibold">
        {m['common.mail.selected']({ count: mail.bulkSelected.length })}
      </span>
      {actions.map((action) => (
        <Tooltip key={action.label}>
          <TooltipTrigger asChild>
            <Button
              variant="ghost"
              size="icon"
              className="size-9 rounded-full"
              aria-label={action.label}
              onClick={() => {
                if (action.run() === false) return;
                setMail((previous) => ({ ...previous, bulkSelected: [] }));
              }}
            >
              <action.icon strokeWidth={1.8} className="size-[18px]!" />
            </Button>
          </TooltipTrigger>
          <TooltipContent>{action.label}</TooltipContent>
        </Tooltip>
      ))}
    </div>
  );
}

export function ZenFolderSelect() {
  const { folder = 'inbox' } = useParams<{ folder: string }>();
  const navigate = useNavigate();
  const { pathname } = useLocation();
  const items = navigationConfig.mail.sections.flatMap((section) => section.items);
  const currentFolder =
    items.find((item) => item.url === pathname) ??
    items.find((item) => item.url === `/mail/${folder}`);

  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button
          variant="ghost"
          title={currentFolder?.title ?? folder}
          className="h-9 min-w-0 gap-1.5 px-1.5 text-xl font-semibold tracking-[-0.025em]"
        >
          <span className="min-w-0 truncate">{currentFolder?.title ?? folder}</span>
          <ChevronDown className="text-muted-foreground size-4 shrink-0" />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start">
        {items.map((item) => (
          <DropdownMenuItem key={item.url} onClick={() => navigate(item.url)}>
            <item.icon strokeWidth={1.8} />
            {item.title}
          </DropdownMenuItem>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

export function ComposeButton() {
  const openComposer = useOpenComposer();
  const label = m['common.mail.compose']();
  return (
    <button
      type="button"
      aria-label={label}
      onMouseEnter={prefetchComposer}
      onFocus={prefetchComposer}
      onClick={() => openComposer()}
      className="bg-primary text-primary-foreground inline-flex h-[37px] shrink-0 items-center gap-2.5 rounded-full px-5 text-sm font-semibold shadow-(--shadow-pop) outline-none transition-opacity focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2 active:opacity-60 max-[420px]:px-3"
    >
      <SquarePen strokeWidth={1.9} className="size-4" />
      <span className="max-[420px]:sr-only">{label}</span>
    </button>
  );
}
