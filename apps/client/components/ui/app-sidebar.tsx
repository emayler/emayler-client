import { m } from '@/paraglide/messages';
import { useConnections, useActiveConnection } from '@/hooks/use-connections';
import { useOutbox } from '@/hooks/use-outbox';
import { Clock3 } from 'lucide-react';
import { Link } from 'react-router';
import { Sidebar, SidebarContent, SidebarFooter, SidebarHeader } from '@/components/ui/sidebar';
import { navigationConfig } from '@/config/navigation';
import React, { lazy, Suspense, useEffect, useMemo, useState } from 'react';
import { useSession } from '@/lib/auth-client';
import { watchFullscreen } from '@/lib/window-fullscreen';

import { useAiEnabled } from '@/hooks/use-ai-enabled';
import { SidebarTrigger, useSidebar } from '@/components/ui/sidebar';
import { TitlebarDragRegion } from '@/components/ui/titlebar-drag-region';
import { Wordmark } from '@/components/ui/wordmark';
import { useAIFullScreen } from './ai-sidebar-hooks';
import { useStats } from '@/hooks/use-stats';
import { useLocation } from 'react-router';

import { cn, FOLDERS } from '@/lib/utils';
import { AppSwitcher } from './app-switcher';
import { NavUser } from './nav-user';
import { NavMain } from './nav-main';

const CalendarSidebar = lazy(() => import('@/components/calendar/calendar-page').then((c) => ({ default: c.CalendarSidebar })));

export function AppSidebar({ ...props }: React.ComponentProps<typeof Sidebar>) {

  const { isFullScreen: aiFullScreen } = useAIFullScreen();
  const aiEnabled = useAiEnabled();
  // A persisted fullscreen chat must not hide the sidebar once AI is turned off.
  const isFullScreen = aiFullScreen && aiEnabled;

  const { data: stats } = useStats();

  const location = useLocation();
  const { data: session } = useSession();
  const { data: accounts } = useConnections();
  const { data: mailbox } = useActiveConnection();
  const outbox = useOutbox(mailbox?.id).data ?? [];
  const later = outbox.filter((e) => e.held && e.scheduled).length;
  const pending = outbox.length - later;
  const { currentSection, navItems } = useMemo(() => {
    // Find which section we're in based on the pathname
    const section = Object.entries(navigationConfig).find(([, config]) =>
      location.pathname.startsWith(config.path),
    );

    const currentSection = section?.[0] || 'mail';
    // Nothing but the switcher leads to these, and they have no menu of their own.
    if (/^\/(calendar|contacts)/.test(location.pathname)) return { currentSection: 'planning', navItems: [] };
    if (navigationConfig[currentSection]) {
      const items = navigationConfig[currentSection].sections.filter((s) => s.title !== 'Planning').map(section => ({
        ...section, items: section.items.filter(item => item.id !== 'unified' || (accounts?.connections.length ?? 0) > 1).map(item => ({...item})),
      }));

      if (currentSection === 'mail' && stats && stats.length) {
        const inboxItem = items[0]?.items.find((item) => item.id === 'inbox');
        if (inboxItem) {
          inboxItem.badge =
            stats.find((stat) => stat.label?.toLowerCase() === FOLDERS.INBOX)?.count ?? 0;
        }
        const sentItem = items[0]?.items.find((item) => item.id === 'sent');
        if (sentItem) {
          sentItem.badge =
            stats.find((stat) => stat.label?.toLowerCase() === FOLDERS.SENT)?.count ?? 0;
        }
      }

      const laterItem = items[0]?.items.find((item) => item.id === 'scheduled');
      if (currentSection === 'mail' && laterItem) laterItem.badge = later;

      return { currentSection, navItems: items };
    } else {
      return {
        currentSection: '',
        navItems: [],
      };
    }
  }, [location.pathname, stats, accounts, later]);

  const inMail = currentSection === 'mail';
  const { state } = useSidebar();
  const [isNativeFullscreen, setIsNativeFullscreen] = useState(false);

  useEffect(() => {
    const tauri = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
    if (!tauri) return;
    let stop: (() => void) | undefined;
    let cancelled = false;
    void import('@tauri-apps/api/window')
      .then(({ getCurrentWindow }) => {
        if (cancelled) return;
        const win = getCurrentWindow();
        stop = watchFullscreen(window, () => win.isFullscreen(), setIsNativeFullscreen);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
      stop?.();
    };
  }, []);

  return (
    <div>
      {!isFullScreen && (
        <Sidebar
          collapsible="icon"
          {...props}
          className="flex h-screen flex-col items-center select-none"
        >
          {/* The traffic lights share this row with the toggle; the rest of it
              moves the window. */}
          <div className="relative flex h-[52px] w-full shrink-0 items-center justify-end px-4 group-data-[state=collapsed]:hidden">
            <TitlebarDragRegion className="absolute inset-0" />
            <SidebarTrigger className="relative" />
          </div>
          <TitlebarDragRegion
            className={cn(
              'hidden w-full shrink-0 group-data-[state=collapsed]:block',
              isNativeFullscreen ? 'h-3' : 'h-[52px]',
            )}
          />
          <SidebarHeader className="shrink-0 px-4 pt-0 group-data-[state=collapsed]:px-2">
            <Wordmark className="mx-auto h-[30px] w-[139px] shrink-0 group-data-[state=collapsed]:hidden" />
            <SidebarTrigger className="mx-auto hidden group-data-[state=collapsed]:flex" />
            <div className="mt-2 px-2 group-data-[state=collapsed]:px-0"><AppSwitcher /></div>
          </SidebarHeader>
          <SidebarContent className="mt-3 min-h-0 w-full overflow-x-hidden px-4 group-data-[state=collapsed]:px-2">
            <div key={currentSection} className="app-enter">
              {inMail && pending > 0 && (
                <Link to="/mail/inbox?outbox=open" aria-label={`${m['common.outbox.outboxAria']()}, ${pending}`}
                  className="flex h-[34px] items-center gap-3 rounded-[11px] px-[9.5px] text-sm font-medium hover:bg-sidebar-accent group-data-[state=collapsed]:justify-center">
                  <Clock3 strokeWidth={1.8} className="size-[17px] shrink-0" />
                  {state !== 'collapsed' && <>{m['common.outbox.outboxAria']()} <span className="text-muted-foreground ml-auto font-normal tabular-nums">{pending}</span></>}
                </Link>
              )}
              <NavMain items={navItems} />
              {state !== 'collapsed' && location.pathname.startsWith('/calendar') && (
                <Suspense fallback={null}>
                  <CalendarSidebar />
                </Suspense>
              )}
              {/* Labels/folders tree renders inside NavMain (provider-aware heading). */}
            </div>
          </SidebarContent>

          <SidebarFooter className="w-full shrink-0 px-4 pt-2 pb-5 group-data-[state=collapsed]:px-2">
            {session && <NavUser />}
          </SidebarFooter>
        </Sidebar>
      )}
    </div>
  );
}
