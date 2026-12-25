import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type MouseEvent, type PointerEvent } from 'react';
import { CalendarDays, HardDrive, Mail, SlidersHorizontal } from 'lucide-react';
import { Link, useLocation, useNavigate } from 'react-router';
import { useSidebar } from '@/components/ui/sidebar';
import { m } from '@/paraglide/messages';

const APPS = [
  { path: '/mail', to: '/mail/inbox', icon: Mail, label: () => m['common.commandPalette.groups.mail']() },
  { path: '/calendar', to: '/calendar', icon: CalendarDays, label: () => m['common.calendar.calendar']() },
  { path: '/files', to: '/files', icon: HardDrive, label: () => m['common.files.title']() },
  { path: '/settings', to: '/settings/general', icon: SlidersHorizontal, label: () => m['common.actions.settings']() },
];
const LAST = APPS.length - 1;

// The web app's sizes, a little tighter when the sidebar is dragged narrow.
// globals.css places the icons with the same numbers.
const slot = (tall: boolean, wide: number) => (tall ? { step: 38, w: 36, h: 36 } : { step: wide, w: wide, h: 36 });

// The web app's spring (stiffness 700, damping 52), written out as steps: macOS
// runs those on the graphics chip, so the pill keeps gliding while the next page
// is being drawn. A linear() easing would not run there.
const SPRING = (() => {
  const all: number[] = [];
  for (let x = 0, v = 0; 1 - x > 0.002 || Math.abs(v) > 0.05;) {
    v += (700 * (1 - x) - 52 * v) / 240;
    all.push((x += v / 240));
  }
  const steps = Array.from({ length: 25 }, (_, i) => (i === 0 ? 0 : i === 24 ? 1 : all[Math.round((i * (all.length - 1)) / 24)]!));
  return { steps, duration: (all.length * 1000) / 240 };
})();

const still = () => matchMedia('(prefers-reduced-motion: reduce)').matches;

/**
 * Mail, calendar, files and settings, with the web app's slider. One pill marks
 * where you are: it glides to what you press, and can be dragged.
 */
export function AppSwitcher() {
  const { state, isMobile, setOpenMobile, sidebarWidth } = useSidebar();
  const tall = state === 'collapsed' && !isMobile;
  // 32 is the room beside the bar, 8 its own edge.
  const wide = isMobile ? 46 : Math.min(46.25, (sidebarWidth - 40) / APPS.length);
  const { pathname, search } = useLocation();
  const navigate = useNavigate();
  const bar = useRef<HTMLElement>(null);
  const pill = useRef<HTMLSpanElement>(null);
  const moving = useRef<Animation | null>(null);
  const placed = useRef<{ tall: boolean; step: number } | null>(null);
  const drag = useRef<{ x: number; y: number; at: number; moved: boolean; last: number; time: number; speed: number } | null>(null);
  const byPointer = useRef(false);
  // Contacts are part of mail.
  const contacts = pathname.startsWith('/contacts');
  const here = contacts ? 0 : APPS.findIndex((a) => pathname.startsWith(a.path));
  const [picked, setPicked] = useState<number | null>(null);
  const shown = picked ?? here;

  useEffect(() => setPicked(null), [pathname]);

  // Positions count in items.
  const { step } = slot(tall, wide);
  const at = (pos: number, stretch = 1) => {
    const squash = 1 - (stretch - 1) * 0.35;
    return `translate${tall ? 'Y' : 'X'}(${pos * step}px) scale(${tall ? `${squash}, ${stretch}` : `${stretch}, ${squash}`})`;
  };
  const position = () => {
    const t = new DOMMatrix(getComputedStyle(pill.current!).transform);
    return (tall ? t.m42 : t.m41) / step;
  };
  const glide = (to: number) => {
    const el = pill.current;
    if (!el) return;
    const from = position();
    moving.current?.cancel();
    el.style.transform = at(to);
    const far = Math.abs(to - from);
    if (far < 0.01) return;
    if (still()) {
      moving.current = el.animate([{ transform: at(from) }, { transform: at(to) }], { duration: 140, easing: 'ease-out' });
      return;
    }
    // Widest halfway there, which the spring reaches at 38%.
    const most = Math.min(0.12 + 0.05 * (far - 1), 0.26);
    moving.current = el.animate(
      SPRING.steps.map((p) => {
        const [way, wide] = p < 0.38 ? [(p / 0.38) * 0.5, p / 0.38] : [0.5 + ((p - 0.38) / 0.62) * 0.5, (1 - p) / 0.62];
        return { transform: at(from + (to - from) * way, 1 + most * wide) };
      }),
      { duration: SPRING.duration },
    );
  };
  // The sidebar folded or opened: the pill turns with the icons.
  const turn = () => {
    const el = pill.current!;
    moving.current?.cancel();
    el.style.transform = at(shown);
    if (still()) return;
    const was = slot(!tall, wide);
    const now = slot(tall, wide);
    const old = tall ? `translate(${shown * was.step}px, 0)` : `translate(0, ${shown * was.step}px)`;
    const next = tall ? `translate(0, ${shown * now.step}px)` : `translate(${shown * now.step}px, 0)`;
    moving.current = el.animate(
      [{ transform: old, width: `${was.w}px`, height: `${was.h}px` }, { transform: next, width: `${now.w}px`, height: `${now.h}px` }],
      { duration: 320, easing: 'cubic-bezier(0.32, 0.72, 0, 1)' },
    );
  };

  useLayoutEffect(() => {
    if (shown < 0 || drag.current?.moved || !pill.current) return;
    const was = placed.current;
    placed.current = { tall, step };
    if (was && was.tall !== tall) turn();
    else if (was?.step === step) glide(shown);
    else {
      // First drawn, or the sidebar is being dragged: no travel.
      moving.current?.cancel();
      pill.current.style.transform = at(shown);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [shown, tall, step]);

  const target = (i: number) =>
    APPS[i]!.path === '/settings' ? `/settings/general?from=${encodeURIComponent(pathname.startsWith('/settings') ? '/mail' : pathname + search)}` : APPS[i]!.to;
  const go = (i: number) => {
    if (i === here && !contacts) return setPicked(null);
    setPicked(i);
    setOpenMobile(false);
    void navigate(target(i));
  };

  const under = (e: PointerEvent) => {
    const box = bar.current!.getBoundingClientRect();
    const part = tall ? e.clientY - box.top - 4 : e.clientX - box.left - 4;
    return Math.max(0, Math.min(LAST, part / step - 0.5));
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
    <nav ref={bar} className="switcher" data-tall={tall || undefined} style={{ '--wide': `${wide}px` } as CSSProperties} aria-label={m['common.app.navigation']()}
      onPointerDown={down} onPointerMove={move} onPointerUp={up} onPointerCancel={cancel}>
      <span ref={pill} className="switcher-pill" style={{ visibility: shown < 0 ? 'hidden' : undefined }} aria-hidden />
      {APPS.map((app, i) => (
        <Link key={app.path} to={target(i)} prefetch="render" draggable={false} aria-label={app.label()} title={app.label()}
          aria-current={i === here ? 'page' : undefined} data-on={i === shown || undefined} style={{ '--i': i } as CSSProperties}
          onClick={(e: MouseEvent) => { if (byPointer.current || (i === here && !contacts)) e.preventDefault(); }}>
          <app.icon size={18} strokeWidth={1.8} />
        </Link>
      ))}
    </nav>
  );
}
