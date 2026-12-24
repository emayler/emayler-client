/**
 * Drafts the user just discarded in this session. A discarded draft no longer exists, so
 * nothing may fetch it again or tell the user it "failed to load": the composer that was
 * showing it is closing, and a stale observer or retry can still ask for it for a moment.
 * Marked before the delete is sent, cleared only if the delete fails (the draft is back).
 */
const discarded = new Set<string>();

export const markDraftDiscarded = (id: string | null | undefined) => {
  if (id) discarded.add(id);
};

export const unmarkDraftDiscarded = (id: string | null | undefined) => {
  if (id) discarded.delete(id);
};

export const isDraftDiscarded = (id: string | null | undefined) => !!id && discarded.has(id);

/**
 * Decides whether a draft that failed to load deserves a toast: once per draft id, and never
 * for a draft that was just discarded (the closing composer still observes it for a moment).
 */
export const createDraftLoadErrorGate = () => {
  let toastedFor: string | null = null;
  return (id: string | null | undefined): boolean => {
    if (!id || isDraftDiscarded(id) || toastedFor === id) return false;
    toastedFor = id;
    return true;
  };
};
