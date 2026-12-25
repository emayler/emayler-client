import { DavSync } from '@/components/dav-sync';
import { ComposeDock } from '@/components/mail/compose-dialog';
import { HotkeyProviderWrapper } from '@/components/providers/hotkey-provider-wrapper';
import { CommandPaletteProvider } from '@/components/context/command-palette-context';
import { SidebarHotkey } from '@/components/providers/sidebar-hotkey';
import { AppSidebar } from '@/components/ui/app-sidebar';
import { SidebarInset, SidebarProvider } from '@/components/ui/sidebar';
import { TitlebarDragRegion } from '@/components/ui/titlebar-drag-region';
import { SidePanel } from '@/components/side-panel';
import { Outlet, useLocation } from 'react-router';

// Classic shell: the sidebar (account switcher, folders with unread
// badges, labels, settings nav) wraps every authenticated route. Upstream
// shipped this component dormant in favor of the zen navbar; OpenMayl mounts
// both — the sidebar for navigation, the zen navbar stays as the in-list
// toolbar. Toggle with the rail button or Cmd/Ctrl+B.
export default function Layout() {
  const { pathname } = useLocation();
  return (
    <CommandPaletteProvider>
      <HotkeyProviderWrapper>
        <SidebarProvider className="app-shell bg-transparent">
          <AppSidebar />
          <SidebarHotkey />
          <SidebarInset className="h-svh w-full min-w-0 overflow-hidden bg-transparent">
            {/* The gap above the surface moves the window. */}
            <TitlebarDragRegion className="absolute inset-x-0 top-0 z-chrome h-2.5" />
            <div className="flex min-h-0 flex-1">
              <div className="app-surface">
                <Outlet />
              </div>
              {pathname.startsWith('/mail') && <SidePanel />}
            </div>
          </SidebarInset>
          <ComposeDock />
          <DavSync />
        </SidebarProvider>
      </HotkeyProviderWrapper>
    </CommandPaletteProvider>
  );
}
