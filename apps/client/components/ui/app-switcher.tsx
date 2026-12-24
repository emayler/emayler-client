import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type MouseEvent, type PointerEvent } from 'react';
import { CalendarDays, Mail, Settings, UsersRound } from 'lucide-react';
import { Link, useLocation, useNavigate } from 'react-router';
import { useSidebar } from '@/components/ui/sidebar';
import { m } from '@/paraglide/messages';

const APPS = [
  { path: '/mail', to: '/mail/inbox', icon: Mail, label: () => m['common.commandPalette.groups.mail']() },
  { path: '/calendar', to: '/calendar', icon: CalendarDays, label: () => m['common.calendar.calendar']() },
  { path: '/contacts', to: '/contacts', icon: UsersRound, label: () => m['common.calendar.contacts']() },
  { path: '/settings', to: '/settings/general', icon: Settings, label: () => m['common.actions.settings']() },
];
const LAST = APPS.length - 1;

const still = () => matchMedia('(prefers-reduced-motion: reduce)').matches;

/**
 * Mail, calendar, contacts and settings, as on the web. One pill marks where
 * you are: it glides to what you press, and can be dragged.
 */
export function AppSwitcher() {
  const { state, isMobile, setOpenMobile } = useSidebar();
  const tall = state === 'collapsed' && !isMobile;
  const { pathname, search } = useLocation();
  const navigate = useNavigate();
  const bar = useRef<HTMLElement>(null);
  const pill = useRef<HTMLSpanElement>(null);
  const moving = useRef<Animation | null>(null);
  const placed = useRef<boolean | null>(null);
  const drag = useRef<{ x: number; y: number; at: number; moved: boolean; last: number; time: number; speed: number } | null>(null);
  const byPointer = useRef(false);
  const here = APPS.findIndex((a) => pathname.startsWith(a.path));
  const [picked, setPicked] = useState<number | null>(null);
  const shown = picked ?? here;

  useEffect(() => setPicked(null), [pathname]);

  // Positions count in items, so the pill fits whatever width the bar has.
  const at = (pos: number, stretch = 1) => {
    const squash = 1 - (stretch - 1) * 0.35;
    return `translate${tall ? 'Y' : 'X'}(${pos * 100}%) scale(${tall ? `${squash}, ${stretch}` : `${stretch}, ${squash}`})`;
  };
  const position = () => {
    const el = pill.current!;
    const t = new DOMMatrix(getComputedStyle(el).transform);
    return tall ? t.m42 / el.offsetHeight : t.m41 / el.offsetWidth;
  };
  const glide = (to: number) => {
    const el = pill.current;
    if (!el) return;
    const from = position();
    moving.current?.cancel();
    el.style.transform = at(to);
    const far = Math.abs(to - from);
    if (far < 0.01) return;
    // Plain curves, not linear(): macOS runs these on the graphics chip, so the
    // pill keeps gliding while the next page is being drawn.
    moving.current = still()
      ? el.animate([{ transform: at(from) }, { transform: at(to) }], { duration: 120, easing: 'ease-out' })
      : el.animate(
          [
            { transform: at(from), easing: 'linear' },
            { transform: at(from + (to - from) * 0.55, 1 + Math.min(0.07 + 0.05 * far, 0.22)), offset: 0.26, easing: 'cubic-bezier(0.2, 0.7, 0.3, 1)' },
            { transform: at(to) },
          ],
          { duration: 230 },
        );
  };

  useLayoutEffect(() => {
    if (shown < 0 || drag.current?.moved || !pill.current) return;
    if (placed.current === tall) glide(shown);
    else {
      moving.current?.cancel();
      pill.current.style.transform = at(shown);
    }
    placed.current = tall;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [shown, tall]);

  const target = (i: number) =>
    APPS[i]!.path === '/settings' ? `/settings/general?from=${encodeURIComponent(pathname.startsWith('/settings') ? '/mail' : pathname + search)}` : APPS[i]!.to;
  const go = (i: number) => {
    if (i === here) return setPicked(null);
    setPicked(i);
    setOpenMobile(false);
    void navigate(target(i));
  };

  const under = (e: PointerEvent) => {
    const box = bar.current!.getBoundingClientRect();
    const part = tall ? (e.clientY - box.top - 3) / (box.height - 6) : (e.clientX - box.left - 3) / (box.width - 6);
    return Math.max(0, Math.min(LAST, part * APPS.length - 0.5));
  };
  const down = (e: PointerEvent) => {
    if (e.button > 0) return;
    const pos = under(e);
    bar.current?.setPointerCapture(e.pointerId);
    drag.current = { x: e.clientX, y: e.clientY, at: Math.round(pos), moved: false, last: pos, time: performance.now(), speed: 0 };
    setPicked(Math.round(pos));
  };
  const move = (e: PointerEvent) => {
    const d = drag.current;
    if (!d || !pill.current) return;
    if (!d.moved && Math.abs(e.clientX - d.x) + Math.abs(e.clientY - d.y) < 6) return;
    if (!d.moved) moving.current?.cancel();
    d.moved = true;
    const pos = under(e);
    const time = performance.now();
    d.speed = d.speed * 0.6 + ((pos - d.last) / Math.max(time - d.time, 1)) * 400;
    Object.assign(d, { last: pos, time });
    pill.current.style.transform = at(pos, still() ? 1 : 1 + Math.min(Math.abs(d.speed) / 56, 0.16));
    if (Math.round(pos) !== d.at) setPicked((d.at = Math.round(pos)));
  };
  const up = (e: PointerEvent) => {
    const d = drag.current;
    drag.current = null;
    if (!d) return;
    byPointer.current = true;
    setTimeout(() => (byPointer.current = false), 0);
    if (!d.moved) return go(d.at);
    // A flick carries the landing by at most half an item.
    const to = Math.max(0, Math.min(LAST, Math.round(under(e) + Math.max(-0.48, Math.min(0.48, d.speed * 0.12)))));
    glide(to);
    go(to);
  };
  const cancel = () => {
    drag.current = null;
    setPicked(null);
    if (here >= 0) glide(here);
  };

  return (
    <nav ref={bar} className="switcher" data-tall={tall || undefined} aria-label={m['common.app.navigation']()}
      onPointerDown={down} onPointerMove={move} onPointerUp={up} onPointerCancel={cancel}>
      <span ref={pill} className="switcher-pill" style={{ visibility: shown < 0 ? 'hidden' : undefined }} aria-hidden />
      {APPS.map((app, i) => (
        <Link key={app.path} to={target(i)} prefetch="render" draggable={false} aria-label={app.label()} title={app.label()}
          aria-current={i === here ? 'page' : undefined} data-on={i === shown || undefined} style={{ '--i': i } as CSSProperties}
          onClick={(e: MouseEvent) => { if (byPointer.current || i === here) e.preventDefault(); }}>
          <app.icon size={18} strokeWidth={1.8} />
        </Link>
      ))}
    </nav>
  );
}
