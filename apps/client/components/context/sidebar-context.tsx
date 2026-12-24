import {
  SIDEBAR_COOKIE_MAX_AGE,
  SIDEBAR_COOKIE_NAME,
  SIDEBAR_WIDTH_ICON,
} from '@/lib/constants';
import { useIsMobile } from '@/hooks/use-mobile';
import { cn, getCookie } from '@/lib/utils';
import * as React from 'react';

export type SidebarContext = {
  state: 'expanded' | 'collapsed';
  settledState: 'expanded' | 'collapsed';
  hasToggled: boolean;
  open: boolean;
  setOpen: (open: boolean) => void;
  openMobile: boolean;
  setOpenMobile: (open: boolean) => void;
  isMobile: boolean;
  toggleSidebar: () => void;
  sidebarWidth: number;
  setSidebarWidth: (width: number) => void;
};

export const SIDEBAR_MIN_WIDTH = 200;
export const SIDEBAR_MAX_WIDTH = 420;
const SIDEBAR_WIDTH_KEY = 'sidebar:width:v2';
const clampSidebarWidth = (w: number) =>
  Math.min(SIDEBAR_MAX_WIDTH, Math.max(SIDEBAR_MIN_WIDTH, Math.round(w)));

export const SidebarContext = React.createContext<SidebarContext | null>(null);

export function useSidebar() {
  const context = React.useContext(SidebarContext);
  if (!context) {
    throw new Error('useSidebar must be used within a SidebarProvider.');
  }

  return context;
}

export const SidebarProvider = React.forwardRef<
  HTMLDivElement,
  React.ComponentProps<'div'> & {
    defaultOpen?: boolean;
    open?: boolean;
    onOpenChange?: (open: boolean) => void;
  }
>(
  (
    {
      defaultOpen = true,
      open: openProp,
      onOpenChange: setOpenProp,
      className,
      style,
      children,
      ...props
    },
    ref,
  ) => {
    const isMobile = useIsMobile();
    const [openMobile, setOpenMobile] = React.useState(false);
    const [sidebarWidth, _setSidebarWidth] = React.useState<number>(() => {
      try {
        const saved = Number(localStorage.getItem(SIDEBAR_WIDTH_KEY));
        return saved ? clampSidebarWidth(saved) : 224;
      } catch {
        return 224;
      }
    });
    const setSidebarWidth = React.useCallback((w: number) => {
      const next = clampSidebarWidth(w);
      _setSidebarWidth(next);
      try {
        localStorage.setItem(SIDEBAR_WIDTH_KEY, String(next));
      } catch {
        // ignore storage failures
      }
    }, []);

    // This is the internal state of the sidebar.
    // We use openProp and setOpenProp for control from outside the component.
    // Initialize from the persisted cookie synchronously (SPA, ssr:false):
    // starting at defaultOpen and flipping in the effect below animated a
    // spurious collapse on every launch for collapsed users.
    const initOpen = () => {
      try {
        const cookie = getCookie(SIDEBAR_COOKIE_NAME);
        return cookie ? cookie === 'true' : defaultOpen;
      } catch {
        return defaultOpen;
      }
    };
    const [_open, _setOpen] = React.useState(initOpen);
    const open = openProp ?? _open;
    const [hasToggled, setHasToggled] = React.useState(false);
    const [_settledOpen, _setSettledOpen] = React.useState(initOpen);
    const settledOpen = openProp ?? _settledOpen;
    React.useEffect(() => {
      if (settledOpen === open) return;
      // Keep in sync with --motion-duration-panel (220ms); transitionend on
      // the sidebar shell settles earlier when motion is reduced/disabled.
      const id = setTimeout(() => _setSettledOpen(open), 220);
      return () => clearTimeout(id);
    }, [open, settledOpen]);
    const setOpen = React.useCallback(
      (value: boolean | ((value: boolean) => boolean)) => {
        const openState = typeof value === 'function' ? value(open) : value;
        if (setOpenProp) {
          setOpenProp(openState);
        } else {
          _setOpen(openState);
        }
        setHasToggled(true);

        // This sets the cookie to keep the sidebar state.
        document.cookie = `${SIDEBAR_COOKIE_NAME}=${openState}; path=/; max-age=${SIDEBAR_COOKIE_MAX_AGE}`;
      },
      [setOpenProp, open],
    );

    // Helper to toggle the sidebar.
    const toggleSidebar = React.useCallback(() => {
      return isMobile ? setOpenMobile((open) => !open) : setOpen((open) => !open);
    }, [isMobile, setOpen, setOpenMobile]);

    React.useEffect(() => {
      // In nextjs, browser apis are guarded so we need to do this in a use effect to not get an error that document is not defined.
      const sidebarCookie = getCookie(SIDEBAR_COOKIE_NAME);
      const isDefaultOpen = sidebarCookie ? sidebarCookie === 'true' : defaultOpen;
      _setOpen(isDefaultOpen);
    }, [defaultOpen]);

    // We add a state so that we can do data-state="expanded" or "collapsed".
    // This makes it easier to style the sidebar with Tailwind classes.
    const state = open ? 'expanded' : 'collapsed';
    const settledState = settledOpen ? 'expanded' : 'collapsed';

    const contextValue = React.useMemo<SidebarContext>(
      () => ({
        state,
        settledState,
        hasToggled,
        open,
        setOpen,
        isMobile,
        openMobile,
        setOpenMobile,
        toggleSidebar,
        sidebarWidth,
        setSidebarWidth,
      }),
      [state, settledState, hasToggled, open, setOpen, isMobile, openMobile, setOpenMobile, toggleSidebar, sidebarWidth, setSidebarWidth],
    );

    return (
      <SidebarContext.Provider value={contextValue}>
          <div
            data-state={state}
            style={
              {
                '--sidebar-width': `${sidebarWidth}px`,
                '--sidebar-width-icon': SIDEBAR_WIDTH_ICON,
                ...style,
              } as React.CSSProperties
            }
            className={cn(
              'group/sidebar-wrapper bg-sidebar-glass flex min-h-svh w-full',
              className,
            )}
            ref={ref}
            onTransitionEnd={(event) => {
              if (
                event.target instanceof HTMLElement &&
                event.target.hasAttribute('data-sidebar-shell') &&
                event.propertyName === 'width'
              ) {
                _setSettledOpen(open);
              }
            }}
            {...props}
          >
            {children}
          </div>
      </SidebarContext.Provider>
    );
  },
);
SidebarProvider.displayName = 'SidebarProvider';

// Mount-fade for blocks that (re)mount when the settled layout flips to
// expanded (compose label, account name/email, labels section): starts
// transparent and fades in next frame. On first mount hasToggled is false,
// so launch paint lands instantly with no animation.
export function useMountFade() {
  const { hasToggled } = useSidebar();
  const [shown, setShown] = React.useState(!hasToggled);
  React.useEffect(() => {
    if (shown) return;
    // Double RAF: the first callback runs before the mount frame paints,
    // so a single RAF flipped opacity before the from-state ever painted
    // and the transition snapped. Deferring to the second frame guarantees
    // one painted frame at opacity 0 for the fade to run from.
    let raf2 = 0;
    const raf = requestAnimationFrame(() => {
      raf2 = requestAnimationFrame(() => setShown(true));
    });
    return () => {
      cancelAnimationFrame(raf);
      cancelAnimationFrame(raf2);
    };
  }, [shown]);
  return shown;
}
