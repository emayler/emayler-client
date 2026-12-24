import { atom, useAtom } from 'jotai';

export type Config = {
  selected: string | null;
  bulkSelected: string[];
  replyComposerOpen: boolean;
  replyAllComposerOpen: boolean;
  forwardComposerOpen: boolean;
  showImages: boolean;
};

const configAtom = atom<Config>({
  selected: null,
  bulkSelected: [],
  replyComposerOpen: false,
  replyAllComposerOpen: false,
  forwardComposerOpen: false,
  showImages: false,
});

/** Persistent mass-select mode (header Select toggle): row clicks toggle
 * bulk selection instead of opening threads. Modifier-key modes in
 * mail-list still take precedence when held. */
export const massSelectAtom = atom(false);

export function useMail() {
  return useAtom(configAtom);
}

export const clearBulkSelectionAtom = atom(null, (get, set) => {
  const current = get(configAtom);
  set(configAtom, { ...current, bulkSelected: [] });
});
