import { SidebarGroup, SidebarMenu, SidebarMenuButton, SidebarMenuItem } from './sidebar';
import { Collapsible, CollapsibleTrigger } from '@/components/ui/collapsible';
import { useCommandPalette } from '../context/command-palette-context.jsx';
import { LabelDialog } from '@/components/labels/label-dialog';
import { useActiveConnection } from '@/hooks/use-connections';
import { useMutation } from '@tanstack/react-query';
import { useMountFade, useSidebar } from '../context/sidebar-context';
import { useTRPC } from '@/providers/query-provider';
import { type NavItem } from '@/config/navigation';
import type { Label as LabelType } from '@/types';
import { Link, useLocation } from 'react-router';
import { Button } from '@/components/ui/button';
import { useLabels } from '@/hooks/use-labels';
import { Badge } from '@/components/ui/badge';
import { useStats } from '@/hooks/use-stats';
import SidebarLabels from './sidebar-labels';
import { useCallback, useRef } from 'react';
import { BASE_URL } from '@/lib/constants';
import { useQueryState } from 'nuqs';
import { Plus } from 'lucide-react';
import { cn } from '@/lib/utils';
import { toast } from 'sonner';
import { m } from '@/paraglide/messages';
import * as React from 'react';

interface IconProps extends React.SVGProps<SVGSVGElement> {
  ref?: React.Ref<SVGSVGElement>;
  startAnimation?: () => void;
  stopAnimation?: () => void;
}
interface NavItemProps extends NavItem {
  isActive?: boolean;
  isExpanded?: boolean;
  onClick?: (e: React.MouseEvent<HTMLAnchorElement>) => void;
  suffix?: React.ComponentType<IconProps>;
  isSettingsPage?: boolean;
}

interface NavMainProps {
  items: {
    title: string;
    items: NavItemProps[];
    isActive?: boolean;
  }[];
}

type IconRefType = SVGSVGElement & {
  startAnimation?: () => void;
  stopAnimation?: () => void;
};

export function NavMain({ items }: NavMainProps) {
  const location = useLocation();
  const pathname = location.pathname;
  const searchParams = React.useMemo(() => new URLSearchParams(location.search), [location.search]);
  const [category] = useQueryState('category');
  const trpc = useTRPC();

  const { mutateAsync: createLabel } = useMutation(trpc.labels.create.mutationOptions());

  const { userLabels, refetch } = useLabels();

  const mountShown = useMountFade();

  /**
   * Validates URLs to prevent open redirect vulnerabilities.
   * Only allows two types of URLs:
   * 1. Absolute paths that start with '/' (e.g., '/mail', '/settings')
   * 2. Full URLs that match our application's base URL
   *
   * @param url - The URL to validate
   * @returns boolean - True if the URL is internal and safe to use
   */
  const isValidInternalUrl = useCallback((url: string) => {
    if (!url) return false;
    if (url.startsWith('/')) return !url.startsWith('//') && !url.includes('\\') &&
      !Array.from(url).some(c=>c.charCodeAt(0)<32);
    try {
      const urlObj = new URL(url, BASE_URL);
      // Prevent redirects to external domains by checking against our base URL
      return urlObj.origin === BASE_URL;
    } catch {
      return false;
    }
  }, []);

  const getHref = useCallback(
    (item: NavItemProps) => {
      // Get the current 'from' parameter
      const currentFrom = searchParams.get('from');

      // Handle settings navigation
      if (item.isSettingsButton) {
        // Include current path with category query parameter if present
        const currentPath = category
          ? `${pathname}?category=${encodeURIComponent(category)}`
          : pathname;
        return `${item.url}?from=${encodeURIComponent(currentPath)}`;
      }

      // Handle back button with redirect protection
      if (item.isBackButton) {
        if (currentFrom) {
          const decodedFrom = currentFrom;
          if (isValidInternalUrl(decodedFrom)) {
            return decodedFrom;
          }
        }
        // Fall back to safe default if URL is missing or invalid
        return '/mail';
      }

      // Handle settings pages navigation
      if (item.isSettingsPage && currentFrom) {
        // Validate and sanitize the 'from' parameter to prevent open redirects
        const decodedFrom = currentFrom;
        if (isValidInternalUrl(decodedFrom)) {
          return `${item.url}?from=${encodeURIComponent(currentFrom)}`;
        }
        // Fall back to safe default if URL validation fails
        return `${item.url}?from=/mail`;
      }

      // Handle category links
      if (item.id === 'inbox' && category) {
        return `${item.url}?category=${encodeURIComponent(category)}`;
      }

      return item.url;
    },
    [pathname, category, searchParams, isValidInternalUrl],
  );

  const { data: activeAccount } = useActiveConnection();

  const isUrlActive = useCallback(
    (url: string) => {
      const urlObj = new URL(
        url,
        typeof window === 'undefined' ? BASE_URL : window.location.origin,
      );
      const cleanPath = pathname.replace(/\/$/, '');
      const cleanUrl = urlObj.pathname.replace(/\/$/, '');

      if (cleanPath !== cleanUrl) return false;

      const urlParams = new URLSearchParams(urlObj.search);
      const currentParams = new URLSearchParams(searchParams);

      for (const [key, value] of urlParams) {
        if (currentParams.get(key) !== value) return false;
      }
      return true;
    },
    [pathname, searchParams],
  );

  const onSubmit = async (data: LabelType) => {
    toast.promise(createLabel(data), {
      loading: m['common.actions.creatingLabel'](),
      success: m['common.actions.labelCreated'](),
      error: m['common.actions.failedToCreateLabel'](),
      finally: () => {
        refetch();
      },
    });
  };

  return (
    <SidebarGroup className={`py-0 md:px-0`}>
      <SidebarMenu className="gap-0">
        {items.map((section) => {
          const apart = section.title === 'People' || section.items.some((item) => item.destructive);
          return (
          <Collapsible
            key={section.title}
            defaultOpen={section.isActive}
            className="group/collapsible"
          >
            <SidebarMenuItem>
              {apart && <div className="h-3.5" aria-hidden />}
              <div className="z-local space-y-px">
                {section.items.map((item) => (
                  <NavItem
                    key={item.url}
                    {...item}
                    isActive={isUrlActive(item.url)}
                    href={getHref(item)}
                    target={item.target}
                    title={item.title}
                  />
                ))}
              </div>
            </SidebarMenuItem>
          </Collapsible>
          );
        })}
        {/^\/(mail|contacts)/.test(pathname) && (
          <Collapsible defaultOpen={true} className={`group/collapsible flex-col transition-opacity duration-75 group-data-[state=collapsed]:hidden ${mountShown ? '' : 'opacity-0'}`}>
            <SidebarMenuItem className="mt-5 mb-4">
              <div className="mb-0.5 flex h-8 items-center justify-between pr-0.5 pl-[9px]">
                <span className="text-muted-foreground text-sm ">
                  {activeAccount?.providerId === 'google' ? m['common.mail.labels']() : m['common.mail.folders']()}
                </span>
                {/* IMAP folders can be created too (CREATE mailbox). */}
                {activeAccount?.providerId === 'google' || activeAccount?.providerId === 'imap' ? (
                  <LabelDialog
                    trigger={
                      <Button
                        variant="ghost"
                        size="icon"
                        aria-label={activeAccount?.providerId === 'google' ? 'Create label' : 'Create folder'}
                        title={activeAccount?.providerId === 'google' ? 'Create label' : 'Create folder'}
                        className="size-7 rounded-md p-0 hover:bg-muted" 
                      >
                        <Plus className="text-muted-foreground size-4 " />
                      </Button>
                    }
                    onSubmit={onSubmit}
                  />
                ) : activeAccount?.providerId === 'microsoft' ? null : null}
              </div>

              {activeAccount ? <SidebarLabels data={userLabels ?? []} /> : null}
            </SidebarMenuItem>
          </Collapsible>
        )}
      </SidebarMenu>
    </SidebarGroup>
  );
}

function NavItem(item: NavItemProps & { href: string }) {
  const iconRef = useRef<IconRefType>(null);
  const { data: stats } = useStats();
  const { clearAllFilters } = useCommandPalette();

  const { setOpenMobile } = useSidebar();

  if (item.disabled) {
    return (
      <SidebarMenuButton
        tooltip={item.title}
        className="flex cursor-not-allowed items-center opacity-50"
      >
        {item.icon && <item.icon ref={iconRef} className="relative mr-2.5 h-3 w-3.5 group-data-[state=collapsed]:mr-0" />}
        <p className="relative bottom-px mt-0.5 truncate text-sm transition-opacity duration-75 group-data-[state=collapsed]:hidden group-data-[collapsible=icon]:hidden">{item.title}</p>
      </SidebarMenuButton>
    );
  }

  const handleClick = (e: React.MouseEvent) => {
    if (item.onClick) {
      item.onClick(e as React.MouseEvent<HTMLAnchorElement>);
    }
    clearAllFilters();
    setOpenMobile(false);
  };

  return (
    <Collapsible defaultOpen={item.isActive}>
      <CollapsibleTrigger asChild>
        <SidebarMenuButton
          asChild
          tooltip={item.title}
          className={cn(
            'h-[34px] gap-3 rounded-[11px] px-[9.5px] py-0 font-medium tracking-[-0.01em] hover:bg-sidebar-accent group-data-[state=collapsed]:mx-auto group-data-[state=collapsed]:justify-center',
            item.isActive && 'bg-selected-nav font-semibold hover:bg-selected-nav',
            item.destructive && 'text-danger-accent hover:text-danger-accent focus-visible:text-danger-accent',
          )}
          onClick={handleClick}
        >
          <Link aria-label={item.title} aria-current={item.isActive ? "page" : undefined} target={item.target} to={item.href}>
            {item.icon && <item.icon ref={iconRef} strokeWidth={1.8} className="size-[17px]! shrink-0" />}
            <p className="min-w-0 flex-1 truncate text-sm transition-opacity duration-75 group-data-[state=collapsed]:hidden group-data-[collapsible=icon]:hidden">
              {item.title}
            </p>
            {/* A mail folder can be called Contacts too; its count is not this row's. */}
            {stats && item.id !== 'contacts' &&
              (() => {
                // Count labels are engine-side UPPERCASE folder names; config
                // ids are lowercase and pluralized (drafts). Alias-cover both.
                const alias = (id?: string) =>
                  id?.toLowerCase() === 'drafts' ? 'draft' : id?.toLowerCase();
                const stat = stats.find(
                  (s) => s.label?.toLowerCase() === alias(item.id),
                );
                const count = stat?.count ?? item.badge ?? 0;
                return count > 0 ? (
                  <Badge data-folder-count="" className="text-muted-foreground ml-auto shrink-0 border-none bg-transparent p-0 text-sm font-normal tabular-nums transition-opacity duration-75 group-data-[state=collapsed]:hidden">
                    {count.toLocaleString()}
                  </Badge>
                ) : null;
              })()}
          </Link>
        </SidebarMenuButton>
      </CollapsibleTrigger>
    </Collapsible>
  );
}
