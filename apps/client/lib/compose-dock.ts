import { atom, useSetAtom } from 'jotai';
import { toast } from 'sonner';
import { m } from '@/paraglide/messages';

export type ComposeSeed = {
  draftId?: string | null;
  initialTo?: string;
  initialCc?: string;
  initialBcc?: string;
  initialSubject?: string;
  initialBody?: string;
  followUp?: {
    threadId: string;
    replyToMessageId: string;
    inReplyTo?: string;
    references?: string;
  };
};

export const composeDock = atom<{ seed: ComposeSeed; minimized: boolean } | null>(null);
/** True while the reading pane is on screen: writing happens inside it. */
export const composePane = atom(false);
export const composing = atom((get) => !!get(composeDock));

export const openComposer = atom(null, (get, set, seed: ComposeSeed = {}) => {
  const current = get(composeDock);
  if (current) {
    if (
      Object.values(seed).some(Boolean) &&
      (!seed.draftId || seed.draftId !== current.seed.draftId)
    ) {
      toast.info(m['common.navUser.closeCurrentMessageBeforeAnotherDraft']());
    }
    set(composeDock, { ...current, minimized: false });
    return;
  }
  set(composeDock, { seed, minimized: false });
});

export function useOpenComposer() {
  return useSetAtom(openComposer);
}

export type SaveAndCloseComposer = () => Promise<boolean>;

/** Active composer's save-and-close handler, registered by CreateEmail.
 * Resolves true only after the draft was persisted (or there was nothing to
 * save); false leaves the composer open so callers can abort. */
export const composerSaveAndClose = atom<{ handler: SaveAndCloseComposer } | null>(null);

/** Save-and-close path used by guarded actions (account switch / sign out):
 * awaits the active composer's save-and-close promise before clearing the
 * dock. Resolves false without clearing when the save fails so callers do not
 * switch account or sign out. */
export const closeComposer = atom(null, async (get, set): Promise<boolean> => {
  const registered = get(composerSaveAndClose);
  if (registered) {
    let saved = false;
    try {
      saved = await registered.handler();
    } catch (error) {
      console.error('Failed to save draft before closing composer:', error);
      saved = false;
    }
    if (!saved) return false;
  }
  set(composeDock, null);
  return true;
});

export function useCloseComposer() {
  return useSetAtom(closeComposer);
}
