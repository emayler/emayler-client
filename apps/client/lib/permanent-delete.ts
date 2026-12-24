import { atom, useAtomValue, useSetAtom } from 'jotai';
import { useCallback } from 'react';

export type DeleteConfirm = {
  count: number;
  resolve: (accepted: boolean) => void;
};

/** In-app confirm. window.confirm never appears in this desktop webview, so a
 *  native call returns false and the delete looks like it did nothing. */
export const deleteConfirmAtom = atom<DeleteConfirm | null>(null);

/** Opens the confirm dialog and resolves with the user's answer. Must use
 *  the app's jotai store (the app mounts a <JotaiProvider>): writing via
 *  getDefaultStore would never reach the dialog component. */
export function useConfirmDeleteForever() {
  const pending = useAtomValue(deleteConfirmAtom);
  const setPending = useSetAtom(deleteConfirmAtom);
  return useCallback(
    (count: number): Promise<boolean> => {
      if (count < 1) return Promise.resolve(false);
      pending?.resolve(false);
      return new Promise((resolve) => {
        setPending({ count, resolve });
      });
    },
    [pending, setPending],
  );
}

/** Dialog buttons: answers the waiting caller and clears the dialog. */
export function useSettleDeleteConfirm() {
  const pending = useAtomValue(deleteConfirmAtom);
  const setPending = useSetAtom(deleteConfirmAtom);
  return useCallback(
    (accepted: boolean) => {
      setPending(null);
      pending?.resolve(accepted);
    },
    [pending, setPending],
  );
}
