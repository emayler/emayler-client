import { Link, useLocation, useNavigate, useSearchParams } from 'react-router';
import { ScrollArea } from '@/components/ui/scroll-area';
import { navigationConfig } from '@/config/navigation';
import { ArrowLeft } from '@/components/icons/icons';
import { NavUser } from '@/components/ui/nav-user';
import { Button } from '@/components/ui/button';
import { TitlebarDragRegion } from '@/components/ui/titlebar-drag-region';
import { m } from '@/paraglide/messages';
import { cn } from '@/lib/utils';
import { useState, Fragment, useEffect, useMemo, useRef } from 'react';
import { useTrafficLightInset } from '@/hooks/use-traffic-light-inset';
import { useSettingAnchor } from '@/hooks/use-setting-anchor';
import { settingEntries } from '@/config/settings-search';
import { searchSettings, type SearchableSetting } from '@/lib/settings-search';

/** Only allow `?from=` values that point back into the app. */
function safeFrom(from: string | null) {
  if (!from) return null;
  const decoded = decodeURIComponent(from);
  return decoded.startsWith('/') && !decoded.startsWith('//') ? decoded : null;
}

function useSettingsNav() {
  const { pathname } = useLocation();
  const [searchParams] = useSearchParams();
  const from = safeFrom(searchParams.get('from'));

  const sections = useMemo(
    () =>
      navigationConfig.settings.sections
        .map((section) => ({
          ...section,
          items: section.items
            .filter((item) => !item.isBackButton && !item.disabled)
            .map((item) => ({
              ...item,
              href: from ? `${item.url}?from=${encodeURIComponent(from)}` : item.url,
              active: pathname === item.url || pathname.startsWith(`${item.url}/`),
            })),
        }))
        .filter((section) => section.items.length > 0),
    [from, pathname],
  );

  return { sections, backHref: from ?? '/mail' };
}

const navItemClass =
  'text-muted-foreground hover:text-foreground flex h-9 shrink-0 items-center gap-2 rounded-full px-3.5 text-sm whitespace-nowrap transition-colors hover:bg-surface-hover';
const navItemActiveClass = 'text-foreground bg-surface-active';

export function SettingsLayoutContent({ children }: { children: React.ReactNode }) {
  // Below the sidebar breakpoint the sidebar's 52px title strip is
  // hidden; in the native macOS shell the Back row would sit under the
  // traffic lights, so the header grows top padding to clear them.
  const needsTrafficLightInset = useTrafficLightInset();
  const { pathname } = useLocation();
  const { sections, backHref } = useSettingsNav();
  const navigate = useNavigate();
  const [search, setSearch] = useState('');
  useSettingAnchor();
  const fromQuery = backHref === '/mail' ? '' : `?from=${encodeURIComponent(backHref)}`;
  const navItems = useMemo(() => sections.flatMap((s) => s.items), [sections]);
  const results = useMemo(() => {
    if (!search.trim()) return [];
    const pageTitle = (page: string) => navItems.find((i) => i.url === `/settings/${page}`)?.title ?? '';
    const pages: (SearchableSetting & { href: string })[] = navItems.map((i) => ({
      id: null, page: i.url, pageTitle: '', label: i.title, terms: [], href: i.href,
    }));
    const settings = settingEntries(pageTitle).map((e) => ({ ...e, href: `${e.page}${fromQuery}#${e.id}` }));
    return searchSettings(search, [...pages, ...settings]);
  }, [search, navItems, fromQuery]);
  const activeTabRef = useRef<HTMLAnchorElement | null>(null);

  // Keep the active tab visible in the horizontally scrollable strip (R2/mobile).
  useEffect(() => {
    activeTabRef.current?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
  }, [pathname]);

  return (
    <div className="relative h-full w-full min-w-0">
      {/* Top-edge gutter above the inset panel: window drag/zoom zone. */}
      <TitlebarDragRegion className="absolute inset-x-0 top-0 z-chrome h-2" />
      <div className="bg-panelLight dark:bg-panelDark relative flex h-full min-w-0 flex-col overflow-hidden">
        {/* Header row, visible at every width (mirrors the mail toolbar):
            the window-drag zone must be a row the user can SEE. The old
            invisible 28px band sat above the first visible heading, so
            real-mouse grabs aimed at the heading and missed the drag
            region entirely. Controls stay siblings of the drag spacer. */}
        <div
          className={cn(
            'sticky top-0 z-sticky-raised flex items-center justify-between gap-2 px-4 pt-3 pb-2',
            needsTrafficLightInset && 'pt-8',
          )}
        >
          <div className="flex min-w-0 items-center gap-2 md:hidden">
            <Button
              asChild
              variant="ghost"
              className="text-muted-foreground hover:text-foreground h-7 gap-1.5 rounded-lg px-2 text-sm font-normal"
            >
              <Link to={backHref}>
                <ArrowLeft className="fill-muted-foreground size-3.5" />
                {m['common.actions.back']()}
              </Link>
            </Button>
            <NavUser compact />
          </div>
          <TitlebarDragRegion className="min-w-2 flex-1 self-stretch" />
          <div className="relative min-w-0" onBlur={event => { if (!event.currentTarget.contains(event.relatedTarget)) setSearch(''); }}>
            <input type="search" aria-label={m['navigation.settings.searchSettings']()} placeholder={m['navigation.settings.searchSettings']()} value={search}
              className="h-9 w-full max-w-56 rounded-full bg-muted px-4 text-sm" onChange={e => setSearch(e.target.value)}
              onKeyDown={e => { if (e.key === 'Escape') setSearch(''); if (e.key === 'Enter' && results[0]) { navigate(results[0].href); setSearch(''); } }} />
            {search.trim() && <div className="absolute right-0 top-11 max-h-72 w-64 overflow-auto rounded-2xl bg-popover p-2 text-sm shadow-lg">
              {!results.length && <p className="p-2">{m['pages.settings.ui.noResults']()}</p>}
              {results.map(i => <Link key={i.href} className="block rounded-lg p-2 hover:bg-muted" to={i.href} onClick={() => setSearch('')}>
                {i.label}{i.pageTitle && <span className="text-muted-foreground block text-sm">{i.pageTitle}</span>}
              </Link>)}
            </div>}
          </div>
        </div>

        {/* Mobile: horizontal section switcher */}
        <nav className="flex gap-1 overflow-x-auto px-2 pb-2 md:hidden">
          {sections.map((section) => {
            return (
              <Fragment key={section.title}>
                {section.items.map((item) => (
                  <Link
                    key={item.url}
                    ref={item.active ? activeTabRef : undefined}
                    to={item.href}
                    className={cn(
                      navItemClass,
                      item.active && navItemActiveClass,
                      item.destructive &&
                        'text-danger-accent hover:bg-danger-surface hover:text-danger-accent',
                      item.active && item.destructive && 'bg-danger-surface text-danger-accent',
                    )}
                  >
                    {item.title}
                  </Link>
                ))}
              </Fragment>
            );
          })}
        </nav>

        <div className="flex min-h-0 min-w-0 flex-1">
          {/* Desktop section navigation lives in the app sidebar (classic shell);
              the mobile horizontal switcher above remains for small screens. */}

          <ScrollArea className="min-h-0 min-w-0 max-w-full flex-1">
            <div
              key={pathname}
              className="pane-enter mx-auto w-full min-w-0 max-w-[700px] px-4 pt-4 pb-16 md:px-6"
            >
              {children}
            </div>
          </ScrollArea>
        </div>
      </div>
    </div>
  );
}
