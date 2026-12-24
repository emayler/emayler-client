import type { QueryClient, QueryKey } from '@tanstack/react-query';
import type { ParsedMessage } from '@/types';

/**
 * Optimistic edits of the thread caches a draft shows up in, so saving or discarding a draft is
 * visible at once instead of after the next `mail.get` / `drafts.forThread` round trip. The
 * server answer still wins: callers invalidate right after, these only bridge the gap.
 */
export interface ThreadDraftCacheKeys {
  /** `mail.get` key of the thread. */
  thread: QueryKey;
  /** `drafts.forThread` key of the thread. */
  forThread: QueryKey;
}

export interface SavedDraftSnapshot {
  /** Id the draft now has (what `drafts.create` returned). */
  id: string;
  /**
   * Id the draft was opened under when that was a synced server copy: the save replaces
   * that copy, so its card must not linger next to the new one.
   */
  replacesId?: string | null;
  threadId: string;
  subject: string;
  to: string[];
  cc?: string[];
  bcc?: string[];
  /** Editor HTML. */
  html: string;
  fromEmail?: string | null;
  inReplyTo?: string;
  references?: string;
  receivedOn: string;
}

interface ThreadData {
  messages: ParsedMessage[];
  isLatestDraft?: boolean;
  [key: string]: unknown;
}

interface DraftRef {
  draftId: string;
  messageId: string;
}

const participants = (emails: string[] | undefined) =>
  (emails ?? []).filter(Boolean).map((email) => ({ email }));

export const draftMessageFromSnapshot = (snapshot: SavedDraftSnapshot): ParsedMessage => ({
  id: snapshot.id,
  title: snapshot.fromEmail ?? '',
  subject: snapshot.subject,
  tags: [],
  sender: { email: snapshot.fromEmail ?? '' },
  to: participants(snapshot.to),
  cc: snapshot.cc?.length ? participants(snapshot.cc) : null,
  bcc: snapshot.bcc?.length ? participants(snapshot.bcc) : null,
  tls: false,
  receivedOn: snapshot.receivedOn,
  unread: false,
  body: snapshot.html,
  processedHtml: '',
  blobUrl: '',
  decodedBody: snapshot.html,
  inReplyTo: snapshot.inReplyTo,
  references: snapshot.references,
  threadId: snapshot.threadId,
  isDraft: true,
});

/** Shows a just-saved draft in its thread (one card, replacing the copy it was opened from). */
export function upsertDraftInThreadCache(
  queryClient: QueryClient,
  keys: ThreadDraftCacheKeys,
  snapshot: SavedDraftSnapshot,
): void {
  queryClient.setQueryData<ThreadData | undefined>(keys.thread, (old) => {
    // Never invent a thread that is not loaded: its own fetch will include the draft.
    if (!old) return old;
    const next = draftMessageFromSnapshot(snapshot);
    const replaced = new Set([snapshot.id, snapshot.replacesId].filter(Boolean) as string[]);
    const existing = old.messages.findIndex((m) => m.isDraft && m.id === snapshot.id);
    // Keep the draft's slot when it is already there; otherwise it is the newest thing.
    const messages = old.messages.filter(
      (m, index) => !(m.isDraft && replaced.has(m.id) && index !== existing),
    );
    const at = messages.findIndex((m) => m.isDraft && m.id === snapshot.id);
    if (at >= 0) messages[at] = next;
    else messages.push(next);
    return { ...old, messages, isLatestDraft: !!messages[messages.length - 1]?.isDraft };
  });
  queryClient.setQueryData<DraftRef[] | undefined>(keys.forThread, (old) => {
    const replaced = new Set([snapshot.id, snapshot.replacesId].filter(Boolean) as string[]);
    // Not cached yet: seed it so the new card is actionable at once; callers invalidate it
    // right after, which fetches the full list.
    const kept = (old ?? []).filter((d) => !replaced.has(d.draftId) && !replaced.has(d.messageId));
    const added: DraftRef[] = [{ draftId: snapshot.id, messageId: snapshot.id }];
    if (snapshot.replacesId && snapshot.replacesId !== snapshot.id) {
      added.push({ draftId: snapshot.id, messageId: snapshot.replacesId });
    }
    return [...added, ...kept];
  });
}

/** Takes discarded drafts out of their thread right away, whichever id the card carries. */
export function removeDraftsFromThreadCache(
  queryClient: QueryClient,
  keys: ThreadDraftCacheKeys,
  draftIds: readonly string[],
): void {
  const gone = new Set(draftIds.filter(Boolean));
  if (!gone.size) return;
  queryClient.setQueryData<ThreadData | undefined>(keys.thread, (old) => {
    if (!old) return old;
    const messages = old.messages.filter((m) => !(m.isDraft && gone.has(m.id)));
    if (messages.length === old.messages.length) return old;
    return { ...old, messages, isLatestDraft: !!messages[messages.length - 1]?.isDraft };
  });
  queryClient.setQueryData<DraftRef[] | undefined>(keys.forThread, (old) => {
    if (!old) return old;
    const kept = old.filter((d) => !gone.has(d.draftId) && !gone.has(d.messageId));
    return kept.length === old.length ? old : kept;
  });
}
