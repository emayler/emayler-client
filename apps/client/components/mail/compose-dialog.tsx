import { composeDock, composePane, useOpenComposer } from '@/lib/compose-dock';
import { useAnimations } from '@/hooks/use-animations';
import { useAtom, useAtomValue } from 'jotai';
import { m } from '@/paraglide/messages';
import { useEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { parseAsString, useQueryState, useQueryStates } from 'nuqs';

// The composer (tiptap editor + extensions) is large; keep it out of the initial
// inbox bundle and only fetch it when compose is opened (or prefetched on hover).
type CreateEmailModule = typeof import('@/components/create/create-email');
let LoadedCreateEmail: CreateEmailModule['CreateEmail'] | null = null;
let composerPrefetch: Promise<void> | null = null;
const loadCreateEmail = () =>
  import('@/components/create/create-email').then((mod) => {
    LoadedCreateEmail = mod.CreateEmail;
  });

export function prefetchComposer() {
  if (LoadedCreateEmail) return Promise.resolve();
  composerPrefetch ??= loadCreateEmail().catch(() => {
    composerPrefetch = null;
  });
  return composerPrefetch;
}

// Keep in sync with --motion-duration-pop in globals.css.
const COMPOSE_EXIT_MS = 175;

export function ComposeDock() {
  const [dock, setDock] = useAtom(composeDock);
  const open = useOpenComposer();
  const animationsEnabled = useAnimations();
  const [{ isComposeOpen, draftId, to }, clear] = useQueryStates({
    isComposeOpen: parseAsString,
    draftId: parseAsString,
    to: parseAsString,
  });
  useEffect(() => {
    if (isComposeOpen !== 'true') return;
    open({ draftId, initialTo: to ?? '' });
    void clear({ isComposeOpen: null, draftId: null, to: null });
  }, [isComposeOpen, draftId, to, open, clear]);

  // Opening a mail while writing over the reading pane tucks the message into its small bar.
  const pane = useAtomValue(composePane);
  const [threadId] = useQueryState('threadId');
  const lastThread = useRef(threadId);
  useEffect(() => {
    if (lastThread.current === threadId) return;
    lastThread.current = threadId;
    if (threadId && pane) setDock((current) => current && { ...current, minimized: true });
  }, [threadId, pane, setDock]);

  // Keep the dock mounted for one short exit animation after the atom clears,
  // so closing fades/slides out instead of popping.
  const [displayDock, setDisplayDock] = useState<typeof dock>(null);
  useEffect(() => {
    if (dock) {
      setDisplayDock(dock);
      return;
    }
    if (!displayDock) return;
    const timeout = setTimeout(
      () => setDisplayDock(null),
      animationsEnabled ? COMPOSE_EXIT_MS : 0,
    );
    return () => clearTimeout(timeout);
  }, [dock, displayDock, animationsEnabled]);

  const shownDock = dock ?? displayDock;
  const exiting = !dock && !!displayDock;
  const [loadTick, setLoadTick] = useState(0);

  useEffect(() => {
    if (!shownDock || LoadedCreateEmail) return;
    let cancelled = false;
    void prefetchComposer().then(() => {
      if (!cancelled && LoadedCreateEmail) setLoadTick((value) => value + 1);
    });
    return () => {
      cancelled = true;
    };
  }, [shownDock, loadTick]);

  if (!shownDock) return null;
  const CreateEmail = LoadedCreateEmail;
  if (CreateEmail) {
    return createPortal(
      <CreateEmail
        {...shownDock.seed}
        minimized={shownDock.minimized}
        exiting={exiting}
        onMinimize={() =>
          setDock((current) => current && { ...current, minimized: !current.minimized })
        }
        onExit={() =>
          setDock((current) => (current?.seed === shownDock.seed ? null : current))
        }
      />,
      document.body,
    );
  }

  // Cold open without a preloaded chunk: paint the dock shell (same geometry
  // and dock-enter/exit hooks) with a static skeleton until the chunk lands,
  // instead of a separate "{m['common.composer.openingComposer']()}" box outside the dock.
  return createPortal(
    <section
      data-compose-dock={pane ? 'pane' : 'normal'}
      data-compose-skeleton=""
      data-compose-exiting={exiting ? 'true' : undefined}
      aria-busy="true"
      className="bg-background text-foreground fixed z-dock flex flex-col overflow-hidden"
    >
      <span role="status" className="sr-only">
        {m['common.composer.openingComposer']()}
      </span>
      <div className="compose-gutter flex flex-col gap-4 pt-2" aria-hidden="true">
        <div className="bg-muted my-2 h-6 w-40 rounded-lg" />
        <div className="bg-muted h-5 w-64 rounded-lg" />
        <div className="bg-muted h-5 w-48 rounded-lg" />
      </div>
    </section>,
    document.body,
  );
}
