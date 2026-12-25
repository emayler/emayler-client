// Dev-mode mock transport for the OpenMayl tRPC link (plain JSON, no server).
// Used when the client is not running under Tauri, until the Rust
// `trpc_invoke` command lands. Implements the full contract procedure
// surface over the fixtures in lib/mock/fixtures.ts so the migrated UI
// can be exercised at visual parity.
import {
  defaultAiSettings,
  defaultMailCategories,
  defaultUserSettings,
  registerMockTransport,
  ReSummarizeThread,
  SummarizeMessage,
  SummarizeThread,
  toThreadListSummary,
  EPrompts,
  type AiSettings,
  type IGetThreadResponse,
  type ParsedDraft,
  type ParsedMessage,
  type UserSettings,
} from '@emayl/contract';
import {
  mockAliases,
  mockConnections,
  mockDraftId,
  mockDraftMessageId,
  mockDraftThreadId,
  mockLabels,
  mockOutboxEntries,
  mockTemplates,
  mockThreadConnections,
  mockThreadFolders,
  mockThreads,
  type MockConnection,
  type MockOutboxEntry,
} from './mock/fixtures';

type AnyRecord = Record<string, unknown>;

function clone<T>(value: T): T {
  return typeof structuredClone === 'function' ? structuredClone(value) : (JSON.parse(JSON.stringify(value)) as T);
}

function asRecord(input: unknown): AnyRecord {
  return input && typeof input === 'object' ? (input as AnyRecord) : {};
}

function asStrings(value: unknown): string[] {
  return Array.isArray(value) ? value.filter((v): v is string => typeof v === 'string') : [];
}

function latestOf(thread: IGetThreadResponse): ParsedMessage | undefined {
  return thread.latest ?? [...thread.messages].reverse().find((m) => !m.isDraft);
}

function withLatest(thread: IGetThreadResponse): IGetThreadResponse {
  const copy = clone(thread);
  copy.latest = latestOf(copy);
  copy.hasUnread = copy.messages.some((m) => m.unread && !m.isDraft);
  copy.totalReplies = copy.messages.filter((m) => !m.isDraft).length;
  return copy;
}

interface MockState {
  threads: Map<string, IGetThreadResponse>;
  folders: Map<string, string>;
  connections: MockConnection[];
  defaultConnectionId: string | null;
  labels: typeof mockLabels;
  settings: UserSettings;
  templates: typeof mockTemplates;
  notes: Map<string, AnyRecord[]>;
  drafts: Map<string, ParsedDraft>;
  outbox: Map<string, MockOutboxEntry[]>;
  promptOverrides: Partial<Record<EPrompts, string>>;
  cookiePrefs: { necessary: boolean; analytics: boolean; marketing: boolean; preferences: boolean };
}

const state: MockState = {
  threads: new Map(mockThreads.map((t) => [latestOf(t)?.threadId ?? '', clone(t)])),
  folders: new Map(Object.entries(mockThreadFolders)),
  connections: clone(mockConnections),
  defaultConnectionId: 'conn-personal',
  labels: clone(mockLabels),
  settings: {
    ...clone(defaultUserSettings),
    ai: { ...defaultAiSettings, disabled: true } as AiSettings,
  },
  templates: clone(mockTemplates),
  notes: new Map(),
  drafts: new Map(),
  // Failed sends are shown in tests, or in the browser with ?outbox in the address.
  outbox: new Map(
    import.meta.env.MODE === 'test' || globalThis.location?.search.includes('outbox')
      ? Object.entries(clone(mockOutboxEntries))
      : [],
  ),
  promptOverrides: {},
  cookiePrefs: { necessary: true, analytics: false, marketing: false, preferences: false },
};

// Key threads by their fixture thread id (message.threadId is set on every fixture message).
state.threads = new Map();
for (const thread of mockThreads) {
  const key = thread.messages[0]?.threadId ?? '';
  state.threads.set(key, clone(thread));
}

function threadIdOf(thread: IGetThreadResponse): string {
  return thread.messages[0]?.threadId ?? '';
}

/**
 * Maps the six upstream category searchValue strings (schemas.ts
 * defaultMailCategories) to mock filters, so the sidebar category tabs behave
 * like the real engine's query grammar. Free-text searches still use the
 * substring fallback below.
 */
function categoryQueryFilter(q: string): ((t: IGetThreadResponse) => boolean) | null {
  const s = q.trim();
  const isDraft = (t: IGetThreadResponse) => t.messages.some((m) => m.isDraft === true);
  const folderOf = (t: IGetThreadResponse) => state.folders.get(threadIdOf(t)) ?? 'inbox';
  const hasTag = (t: IGetThreadResponse, id: string) =>
    (latestOf(t)?.tags ?? []).some((x) => x.id === id);
  if (s === 'is:important NOT is:sent NOT is:draft')
    return (t) => hasTag(t, 'IMPORTANT') && folderOf(t) !== 'sent' && !isDraft(t);
  if (s === 'NOT is:draft (is:inbox OR (is:sent AND to:me))')
    return (t) => !isDraft(t) && (folderOf(t) === 'inbox' || folderOf(t) === 'sent');
  if (s === 'is:personal NOT is:sent NOT is:draft')
    return (t) => hasTag(t, 'CATEGORY_PERSONAL') && folderOf(t) !== 'sent' && !isDraft(t);
  if (s === 'is:promotions NOT is:sent NOT is:draft')
    return (t) => hasTag(t, 'CATEGORY_PROMOTIONS') && folderOf(t) !== 'sent' && !isDraft(t);
  if (s === 'is:updates NOT is:sent NOT is:draft')
    return (t) => hasTag(t, 'CATEGORY_UPDATES') && folderOf(t) !== 'sent' && !isDraft(t);
  if (s === 'is:unread NOT is:sent NOT is:draft')
    return (t) => t.messages.some((m) => m.unread) && folderOf(t) !== 'sent' && !isDraft(t);
  return null;
}

function getThreadOrThrow(id: string): IGetThreadResponse {
  const thread = state.threads.get(id);
  if (!thread) throw new Error('Thread not found: ' + id);
  return thread;
}

function tagsOf(message: ParsedMessage) {
  return message.tags ?? [];
}

function setTag(thread: IGetThreadResponse, tagId: string, on: boolean) {
  for (const message of thread.messages) {
    const tags = [...tagsOf(message)];
    const existing = tags.findIndex((t) => t.id === tagId);
    if (on && existing === -1) tags.push({ id: tagId, name: tagId, type: 'system' });
    if (!on && existing !== -1) tags.splice(existing, 1);
    message.tags = tags;
  }
}

function defaultConnection(): MockConnection | null {
  return (
    state.connections.find((c) => c.id === state.defaultConnectionId) ?? state.connections[0] ?? null
  );
}

function connectionWire(connection: MockConnection) {
  return {
    id: connection.id,
    email: connection.email,
    name: connection.name,
    picture: connection.picture,
    createdAt: connection.createdAt,
    providerId: connection.providerId,
  };
}

function seedDrafts() {
  if (state.drafts.size > 0) return;
  const thread = state.threads.get(mockDraftThreadId);
  const draftMessage = thread?.messages.find((m) => m.id === mockDraftMessageId);
  if (!thread || !draftMessage) return;
  state.drafts.set(mockDraftId, {
    id: mockDraftId,
    threadId: mockDraftThreadId,
    inReplyTo: draftMessage.inReplyTo,
    references: draftMessage.references,
    to: draftMessage.to.map((r) => r.email),
    cc: draftMessage.cc?.map((r) => r.email) ?? [],
    bcc: draftMessage.bcc?.map((r) => r.email) ?? [],
    subject: draftMessage.subject,
    content: draftMessage.decodedBody ?? draftMessage.body,
    attachments: draftMessage.attachments?.map((a) => ({
      filename: a.filename,
      mimeType: a.mimeType,
      size: a.size,
      body: a.body,
      headers: a.headers?.map((h) => ({ name: h.name ?? '', value: h.value ?? '' })),
    })),
  });
}


/** Draft id an undone send was restored to, so a repeat undo is idempotent. */
const undoneSends = new Map<string, string>();
/** Sends still inside their undo window (mock of the engine's `held` outbox rows). */
const heldSends = new Map<
  string,
  { accountId: string; timer: ReturnType<typeof setTimeout>; commit: () => void; draft: ParsedDraft }
>();

function handle(path: string, rawInput: unknown): unknown {
  const input = asRecord(rawInput);
  seedDrafts();

  switch (path) {
    case 'mail.syncStatus': {
      const own = state.outbox.get(defaultConnection()?.id ?? '') ?? [];
      const dead = own.filter((e) => e.status === 'dead');
      return {
        importedThreads: state.threads.size,
        remainingThreads: 0,
        pendingImports: 0,
        blockedImports: 0,
        queuedChanges: 0,
        confirmingChanges: 0,
        blockedChanges: dead.length,
        failedOutbox: dead.length,
        lastOutboxError: dead.length ? (dead[dead.length - 1]?.error ?? null) : null,
        paused: false,
        reason: null,
        retryAt: 0,
        reconciling: false,
        quota: null,
      };
    }
    case 'outbox.list': {
      const accountId = String(input.accountId ?? '');
      return clone(state.outbox.get(accountId) ?? []);
    }
    case 'outbox.retry': {
      const accountId = String(input.accountId ?? '');
      const id = String(input.id ?? '');
      const entries = state.outbox.get(accountId) ?? [];
      const index = entries.findIndex((e) => e.id === id);
      if (index === -1) throw new Error('Outbox entry not found for this account');
      // Mirrors the backend guard: an uncertain entry only requeues from
      // the explicit confirmation (acknowledgeUncertain), never from a
      // stale failed row; failed/dead retries need no acknowledgement.
      if (entries[index]!.status === 'uncertain' && input.acknowledgeUncertain !== true) {
        throw new Error(
          'This message is uncertain (delivery unconfirmed); retrying may send a duplicate — confirm the resend first',
        );
      }
      // Synthetic delivery: the retry succeeds, so the entry leaves the list.
      entries.splice(index, 1);
      state.outbox.set(accountId, entries);
      return { success: true };
    }
    case 'outbox.undoSend': {
      const id = String(input.id ?? '');
      const held = heldSends.get(id);
      // Idempotent like the engine: a repeat undo returns the same draft.
      const restored = undoneSends.get(id);
      if (!held && restored && state.drafts.has(restored)) return { draftId: restored };
      if (!held) throw new Error('This message is no longer waiting in its undo window');
      clearTimeout(held.timer);
      heldSends.delete(id);
      state.outbox.set(
        held.accountId,
        (state.outbox.get(held.accountId) ?? []).filter((e) => e.id !== id),
      );
      state.drafts.set(held.draft.id, held.draft);
      undoneSends.set(id, held.draft.id);
      return { draftId: held.draft.id };
    }
    case 'outbox.takeScheduledLate':
      return { count: 0 };
    case 'outbox.sendNow': {
      const id = String(input.id ?? '');
      const held = heldSends.get(id);
      if (!held) throw new Error('This message is no longer waiting in its undo window');
      clearTimeout(held.timer);
      heldSends.delete(id);
      state.outbox.set(
        held.accountId,
        (state.outbox.get(held.accountId) ?? []).filter((e) => e.id !== id),
      );
      held.commit();
      return { success: true };
    }
    case 'outbox.restoreDraft': {
      const accountId = String(input.accountId ?? '');
      const id = String(input.id ?? '');
      const entries = state.outbox.get(accountId) ?? [];
      const index = entries.findIndex((e) => e.id === id);
      if (index === -1) throw new Error('Outbox entry not found for this account');
      const entry = entries[index]!;
      if (entry.kind !== 'send') throw new Error('Only sends can be restored as a draft');
      if (entry.status !== 'failed' && entry.status !== 'dead')
        throw new Error('Only failed sends can be restored as a draft');
      const draftId = 'draft-restored-' + entry.id.replace(/[^a-zA-Z0-9-]/g, '-');
      if (!state.drafts.has(draftId)) {
        state.drafts.set(draftId, {
          id: draftId,
          to: [],
          cc: [],
          bcc: [],
          subject: entry.subject ?? '',
          content: '',
        });
      }
      entries.splice(index, 1);
      state.outbox.set(accountId, entries);
      return { draftId };
    }
    case 'mail.get': {
      const thread = withLatest(clone(getThreadOrThrow(String(input.id))));
      // Mirror the Rust boundary (E-29): decodedBody is the single HTML copy,
      // processedHtml is cleared, and attachment bodies are fetched on demand
      // through mail.getMessageAttachments.
      const stripForWire = (message: ParsedMessage) => {
        message.processedHtml = '';
        for (const attachment of message.attachments ?? []) attachment.body = '';
      };
      thread.messages.forEach(stripForWire);
      if (thread.latest) stripForWire(thread.latest);
      return thread;
    }
    case 'mail.count': {
      const counts: Record<string, number> = {
        INBOX: 0,
        SENT: 0,
        DRAFT: 0,
        SPAM: 0,
        BIN: 0,
        TRASH: 0,
        ARCHIVE: 0,
        SNOOZED: 0,
        IMPORTANT: 0,
        STARRED: 0,
      };
      for (const thread of state.threads.values()) {
        const folder = (state.folders.get(threadIdOf(thread)) ?? 'inbox').toUpperCase();
        if (folder in counts) counts[folder] += 1;
        if (thread.messages.some((m) => m.isDraft)) counts.DRAFT += 0;
        const latest = latestOf(thread);
        if (latest?.tags.some((t) => t.id === 'IMPORTANT')) counts.IMPORTANT += 1;
        if (latest?.tags.some((t) => t.id === 'STARRED')) counts.STARRED += 1;
      }
      return Object.entries(counts).map(([label, count]) => ({ label, count }));
    }
    case 'mail.listThreads': {
      const folder = typeof input.folder === 'string' && input.folder ? input.folder : 'inbox';
      const rawQ = typeof input.q === 'string' ? input.q : '';
      const q = rawQ.toLowerCase();
      const labelIds = asStrings(input.labelIds);
      const defaultId = defaultConnection()?.id;
      const allowed = new Set(['inbox', 'draft', 'sent', 'spam', 'bin', 'archive', 'snoozed']);
      let threads = [...state.threads.values()];
      if (defaultId) {
        threads = threads.filter((t) => (mockThreadConnections[threadIdOf(t)] ?? defaultId) === defaultId || folder === 'inbox' && (mockThreadConnections[threadIdOf(t)] ?? defaultId) === defaultId);
      }
      // Default-connection threads only (unified inbox covers the rest).
      threads = [...state.threads.values()].filter(
        (t) => !defaultId || (mockThreadConnections[threadIdOf(t)] ?? defaultId) === defaultId,
      );
      if (folder === 'draft') {
        threads = threads.filter((t) => t.messages.some((m) => m.isDraft));
      } else if (allowed.has(folder)) {
        if (folder === 'important' || folder === 'starred') {
          const tag = folder.toUpperCase();
          threads = threads.filter((t) => latestOf(t)?.tags.some((x) => x.id === tag));
        } else {
          threads = threads.filter((t) => (state.folders.get(threadIdOf(t)) ?? 'inbox') === folder);
        }
      } else {
        threads = threads.filter(
          (t) =>
            state.folders.get(threadIdOf(t)) === folder ||
            latestOf(t)?.tags.some((x) => x.id === folder),
        );
      }
      if (labelIds.length > 0) {
        threads = threads.filter((t) => latestOf(t)?.tags.some((x) => labelIds.includes(x.id)));
      }
      if (q) {
        const categoryFilter = categoryQueryFilter(rawQ);
        if (categoryFilter) {
          threads = threads.filter(categoryFilter);
        } else {
          threads = threads.filter((t) =>
            t.messages.some(
              (m) =>
                m.subject.toLowerCase().includes(q) ||
                m.sender.email.toLowerCase().includes(q) ||
                (m.decodedBody ?? '').toLowerCase().includes(q),
            ),
          );
        }
      }
      threads.sort((a, b) => {
        const ra = latestOf(a)?.receivedOn ?? '';
        const rb = latestOf(b)?.receivedOn ?? '';
        return rb.localeCompare(ra);
      });
      return {
        threads: threads.map((t) => ({
          id: threadIdOf(t),
          historyId: null,
          summary: toThreadListSummary(withLatest(t)),
        })),
        nextPageToken: null,
      };
    }
    case 'mail.listUnifiedInbox': {
      const threads = [...state.threads.entries()]
        .map(([id, t]) => ({ id, t, summary: toThreadListSummary(withLatest(t)) }))
        .filter((row) => row.summary)
        .sort((a, b) =>
          ((latestOf(b.t)?.receivedOn ?? '')).localeCompare(latestOf(a.t)?.receivedOn ?? ''),
        )
        .map((row) => ({
          id: row.id,
          historyId: null,
          summary: row.summary,
          connectionId: mockThreadConnections[row.id] ?? defaultConnection()?.id ?? 'conn-personal',
        }));
      return {
        threads,
        connections: state.connections.map((c) => ({
          id: c.id,
          email: c.email,
          name: c.name,
          picture: c.picture,
          providerId: c.providerId,
        })),
        failedConnectionIds: [],
        nextPageToken: null,
      };
    }
    case 'mail.markAsRead':
      for (const id of asStrings(input.ids)) {
        const t = state.threads.get(id);
        t?.messages.forEach((m) => (m.unread = false));
      }
      return undefined;
    case 'mail.markAsUnread':
      for (const id of asStrings(input.ids)) {
        const t = state.threads.get(id);
        t?.messages.forEach((m) => {
          if (!m.isDraft) m.unread = true;
        });
      }
      return undefined;
    case 'mail.markAsImportant':
      for (const id of asStrings(input.ids)) {
        const t = state.threads.get(id);
        if (t) setTag(t, 'IMPORTANT', true);
      }
      return undefined;
    case 'mail.toggleStar': {
      const starred = typeof input.starred === 'boolean' ? input.starred : undefined;
      for (const id of asStrings(input.ids)) {
        const t = state.threads.get(id);
        if (!t) continue;
        const current = latestOf(t)?.tags.some((x) => x.id === 'STARRED') ?? false;
        setTag(t, 'STARRED', starred ?? !current);
      }
      return undefined;
    }
    case 'mail.toggleImportant': {
      const important = typeof input.important === 'boolean' ? input.important : undefined;
      for (const id of asStrings(input.ids)) {
        const t = state.threads.get(id);
        if (!t) continue;
        const current = latestOf(t)?.tags.some((x) => x.id === 'IMPORTANT') ?? false;
        setTag(t, 'IMPORTANT', important ?? !current);
      }
      return undefined;
    }
    case 'mail.bulkStar':
      for (const id of asStrings(input.ids)) {
        const t = state.threads.get(id);
        if (t) setTag(t, 'STARRED', true);
      }
      return undefined;
    case 'mail.bulkUnstar':
      for (const id of asStrings(input.ids)) {
        const t = state.threads.get(id);
        if (t) setTag(t, 'STARRED', false);
      }
      return undefined;
    case 'mail.bulkMarkImportant':
      for (const id of asStrings(input.ids)) {
        const t = state.threads.get(id);
        if (t) setTag(t, 'IMPORTANT', true);
      }
      return undefined;
    case 'mail.bulkUnmarkImportant':
      for (const id of asStrings(input.ids)) {
        const t = state.threads.get(id);
        if (t) setTag(t, 'IMPORTANT', false);
      }
      return undefined;
    case 'mail.modifyLabels': {
      const add = asStrings(input.addLabels);
      const remove = asStrings(input.removeLabels);
      for (const id of asStrings(input.threadId)) {
        const t = state.threads.get(id);
        if (!t) continue;
        for (const tag of add) setTag(t, tag, true);
        for (const tag of remove) setTag(t, tag, false);
        const folders: Record<string, string> = { INBOX: 'inbox', TRASH: 'bin', SPAM: 'spam', SNOOZED: 'snoozed' };
        const to = add.map((tag) => folders[tag]).find(Boolean) ?? (remove.some((tag) => folders[tag]) ? 'archive' : undefined);
        if (to) state.folders.set(id, to);
      }
      return undefined;
    }
    case 'mail.delete':
      if (typeof input.id === 'string') state.folders.set(input.id, 'bin');
      return undefined;
    case 'mail.bulkDelete':
      for (const id of asStrings(input.ids)) state.folders.set(id, 'bin');
      return undefined;
    case 'mail.deletePermanent':
      for (const id of asStrings(input.ids)) {
        state.threads.delete(id);
        state.folders.delete(id);
      }
      return { success: true };
    case 'mail.emptyTrash': {
      const ids = [...state.folders].filter(([, folder]) => folder === 'bin').map(([id]) => id);
      for (const id of ids) {
        state.threads.delete(id);
        state.folders.delete(id);
      }
      return { count: ids.length };
    }
    case 'mail.getOriginal': {
      const found = [...state.threads.values()].flatMap((t) => t.messages).find((x) => x.id === input.messageId);
      if (!found) return { raw: null };
      const text = [
        `From: ${found.sender?.name ?? ''} <${found.sender?.email ?? ''}>`, `Date: ${new Date(found.receivedOn).toUTCString()}`,
        `Subject: ${found.subject}`, `Message-ID: <${found.id}@example.com>`, 'MIME-Version: 1.0',
        'Content-Type: text/html; charset=utf-8', '', found.decodedBody || found.body || '',
      ].join('\r\n');
      return { raw: btoa(String.fromCharCode(...new TextEncoder().encode(text))) };
    }
    case 'mail.bulkArchive':
      for (const id of asStrings(input.ids)) state.folders.set(id, 'archive');
      return undefined;
    case 'mail.bulkMute':
      return undefined;
    case 'mail.deleteAllSpam': {
      let count = 0;
      for (const [id, folder] of state.folders) {
        if (folder === 'spam') {
          state.folders.set(id, 'bin');
          count += 1;
        }
      }
      return { success: true, message: 'Deleted spam', count };
    }
    case 'mail.send': {
      const threadId =
        typeof input.threadId === 'string' && input.threadId
          ? input.threadId
          : 'thread-sent-' + Date.now();
      const sender = {
        name: defaultConnection()?.name ?? 'OpenMayl User',
        email: defaultConnection()?.email ?? 'robin@example.com',
      };
      const to = (Array.isArray(input.to) ? input.to : []) as { name?: string; email: string }[];
      const attachments: NonNullable<ParsedMessage['attachments']> = [];
      const serialized = Array.isArray(input.attachments)
        ? (input.attachments as { name?: string; type?: string; size?: number; base64?: string }[])
        : [];
      for (const file of serialized) {
        const filename = typeof file.name === 'string' ? file.name : 'attachment';
        attachments.push({
          attachmentId: `att-sent-${Date.now()}-${attachments.length}`,
          filename,
          mimeType: typeof file.type === 'string' && file.type ? file.type : 'application/octet-stream',
          size: typeof file.size === 'number' ? file.size : 0,
          body: typeof file.base64 === 'string' ? file.base64 : '',
          headers: [
            { name: 'content-disposition', value: `attachment; filename="${filename}"` },
          ],
        });
      }
      // Mirror Rust mail.send: forwarded originals are resolved by name/size
      // from the source thread's stored messages (whose bodies stay intact in
      // mock state even though mail.get strips them from the wire payload).
      const forwardRefs = Array.isArray(input.forwardAttachments)
        ? (input.forwardAttachments as { filename?: string; size?: number }[])
        : [];
      if (typeof input.threadId === 'string' && forwardRefs.length > 0) {
        const source = state.threads.get(input.threadId);
        type StoredAttachment = NonNullable<ParsedMessage['attachments']>[number];
        for (const want of forwardRefs) {
          if (typeof want?.filename !== 'string') continue;
          let found: StoredAttachment | undefined;
          for (const sourceMessage of [...(source?.messages ?? [])].reverse()) {
            const match = (sourceMessage.attachments ?? []).find(
              (candidate) =>
                candidate.filename === want.filename &&
                (want.size == null || candidate.size === want.size),
            );
            if (match) {
              found = match;
              break;
            }
          }
          if (found) attachments.push(clone(found));
        }
      }
      const message: ParsedMessage = {
        id: 'msg-sent-' + Date.now(),
        threadId,
        title: typeof input.subject === 'string' ? input.subject : '',
        subject: typeof input.subject === 'string' ? input.subject : '',
        sender,
        to,
        cc: (input.cc as { name?: string; email: string }[] | undefined) ?? null,
        bcc: (input.bcc as { name?: string; email: string }[] | undefined) ?? null,
        tags: [{ id: 'SENT', name: 'Sent', type: 'system' }],
        tls: true,
        receivedOn: new Date().toISOString(),
        unread: false,
        body: typeof input.message === 'string' ? input.message : '',
        processedHtml: typeof input.message === 'string' ? input.message : '',
        blobUrl: '',
        decodedBody: typeof input.message === 'string' ? input.message : '',
        attachments,
      };
      const commit = () => {
        const existing = state.threads.get(threadId);
        if (existing) existing.messages.push(message);
        else state.threads.set(threadId, { messages: [message], hasUnread: false, totalReplies: 1, labels: [] });
        state.folders.set(threadId, 'sent');
      };
      if (typeof input.draftId === 'string') state.drafts.delete(input.draftId);
      // Same bounds as the Rust engine: 0..60 s.
      const delay = Math.min(
        60,
        Math.max(0, Math.floor(typeof input.sendDelaySeconds === 'number' ? input.sendDelaySeconds : 0)),
      );
      const sendAt = typeof input.sendAt === 'string' ? Date.parse(input.sendAt) : Number.NaN;
      if (Number.isFinite(sendAt)) {
        if (sendAt <= Date.now()) throw new Error('scheduled time must be in the future');
        const scheduledFor = new Date(Math.ceil(sendAt / 1000) * 1000).toISOString();
        const accountId =
          typeof input.accountId === 'string' && input.accountId
            ? input.accountId
            : (defaultConnection()?.id ?? '');
        const outboxId = 'outbox-scheduled-' + Date.now() + '-' + heldSends.size;
        const entries = state.outbox.get(accountId) ?? [];
        entries.push({
          id: outboxId,
          kind: 'send',
          status: 'queued',
          subject: typeof input.subject === 'string' ? input.subject : '',
          error: null,
          canRetry: false,
          canRestoreDraft: false,
          held: true,
          scheduled: true,
          nextAttemptAt: scheduledFor,
        });
        state.outbox.set(accountId, entries);
        return { success: true, outboxId, holdUntil: scheduledFor, scheduledFor, sendDelaySeconds: 0 };
      }
      if (delay <= 0) {
        commit();
        return { success: true };
      }
      const accountId =
        typeof input.accountId === 'string' && input.accountId
          ? input.accountId
          : (defaultConnection()?.id ?? '');
      const outboxId = 'outbox-held-' + Date.now() + '-' + heldSends.size;
      const holdUntil = new Date(Math.ceil(Date.now() / 1000) * 1000 + (delay + 1) * 1000).toISOString();
      const subject = typeof input.subject === 'string' ? input.subject : '';
      const entries = state.outbox.get(accountId) ?? [];
      entries.push({
        id: outboxId,
        kind: 'send',
        status: 'queued',
        subject,
        error: null,
        canRetry: false,
        canRestoreDraft: false,
        held: true,
        nextAttemptAt: holdUntil,
      });
      state.outbox.set(accountId, entries);
      const draft: ParsedDraft = {
        id: 'draft-restored-' + outboxId,
        to: to.map((r) => r.email),
        cc: ((input.cc as { email: string }[] | undefined) ?? []).map((r) => r.email),
        bcc: ((input.bcc as { email: string }[] | undefined) ?? []).map((r) => r.email),
        subject,
        content: typeof input.message === 'string' ? input.message : '',
        fromEmail: typeof input.fromEmail === 'string' ? input.fromEmail : undefined,
        attachments: serialized.map((f) => ({
          filename: typeof f.name === 'string' ? f.name : 'attachment',
          mimeType: typeof f.type === 'string' && f.type ? f.type : 'application/octet-stream',
          size: typeof f.size === 'number' ? f.size : 0,
          body: typeof f.base64 === 'string' ? f.base64 : '',
        })),
      } as ParsedDraft;
      const timer = setTimeout(() => {
        heldSends.delete(outboxId);
        state.outbox.set(
          accountId,
          (state.outbox.get(accountId) ?? []).filter((e) => e.id !== outboxId),
        );
        commit();
      }, delay * 1000);
      heldSends.set(outboxId, { accountId, timer, commit, draft });
      return { success: true, outboxId, holdUntil, sendDelaySeconds: delay };
    }
    case 'mail.getEmailAliases':
      return clone(mockAliases);
    case 'mail.snoozeThreads':
      for (const id of asStrings(input.ids)) state.folders.set(id, 'snoozed');
      return undefined;
    case 'mail.unsnoozeThreads':
      for (const id of asStrings(input.ids)) state.folders.set(id, 'inbox');
      return undefined;
    case 'mail.getMessageAttachments': {
      const messageId = String(input.messageId ?? '');
      for (const thread of state.threads.values()) {
        const message = thread.messages.find((m) => m.id === messageId);
        if (message) {
          return (message.attachments ?? []).map((a) => ({
            filename: a.filename,
            mimeType: a.mimeType,
            size: a.size,
            attachmentId: a.attachmentId,
            headers: (a.headers ?? []).map((h) => ({ name: h.name ?? '', value: h.value ?? '' })),
            body: a.body,
          }));
        }
      }
      return [];
    }
    case 'mail.processEmailContent': {
      const htmlValue = typeof input.html === 'string' ? input.html : '';
      return {
        processedHtml: htmlValue,
        hasBlockedImages: input.shouldLoadImages === false && /<img/i.test(htmlValue),
      };
    }
    case 'drafts.get': {
      const draft = state.drafts.get(String(input.id ?? ''));
      if (!draft) throw new Error('Draft not found: ' + String(input.id ?? ''));
      return clone(draft);
    }
    case 'drafts.list':
      return {
        threads: [...state.drafts.values()].map((d) => ({
          id: d.id,
          historyId: null,
          $raw: null,
        })),
        nextPageToken: null,
      };
    case 'drafts.forThread': {
      const threadId = String(input.threadId ?? '');
      return [...state.drafts.values()]
        .filter((d) => d.threadId === threadId)
        .map((d) => ({ draftId: d.id, messageId: mockDraftMessageId }));
    }
    case 'drafts.create': {
      const id = 'draft-' + Date.now();
      state.drafts.set(id, {
        id,
        threadId: typeof input.threadId === 'string' && input.threadId ? input.threadId : undefined,
        to: typeof input.to === 'string' && input.to ? input.to.split(',').map((s) => s.trim()) : [],
        cc: typeof input.cc === 'string' && input.cc ? input.cc.split(',').map((s) => s.trim()) : [],
        bcc: typeof input.bcc === 'string' && input.bcc ? input.bcc.split(',').map((s) => s.trim()) : [],
        subject: typeof input.subject === 'string' ? input.subject : '',
        content: typeof input.message === 'string' ? input.message : '',
        inReplyTo: typeof input.inReplyTo === 'string' ? input.inReplyTo : undefined,
        references: typeof input.references === 'string' ? input.references : undefined,
      });
      return { id };
    }
    case 'drafts.delete':
      state.drafts.delete(String(input.id ?? ''));
      return { success: true };
    case 'drafts.deleteRows': {
      const ids = new Set(asStrings(input.ids));
      const removed: string[] = [];
      for (const [id, d] of state.drafts) {
        if (ids.has(id) || (d.threadId && ids.has(d.threadId))) {
          state.drafts.delete(id);
          removed.push(id);
        }
      }
      return { success: true, count: removed.length, ids: removed };
    }
    case 'settings.get':
      // Mirror the Tauri boundary: AI has no local transport, always disabled.
      return {
        settings: {
          ...clone(state.settings),
          ai: { ...clone(state.settings).ai, disabled: true },
        },
      };
    case 'settings.save':
      state.settings = { ...state.settings, ...(input as Partial<UserSettings>) } as UserSettings;
      state.settings.ai = { ...state.settings.ai, disabled: true };
      return { success: true };
    case 'connections.list':
      return { connections: state.connections.map(connectionWire), disconnectedIds: [] };
    case 'connections.getDefault': {
      const connection = defaultConnection();
      return connection ? connectionWire(connection) : null;
    }
    case 'connections.setDefault':
      state.defaultConnectionId = String(input.connectionId ?? '');
      return undefined;
    case 'connections.delete': {
      const id = String(input.connectionId ?? '');
      state.connections = state.connections.filter((c) => c.id !== id);
      if (state.defaultConnectionId === id) state.defaultConnectionId = state.connections[0]?.id ?? null;
      return undefined;
    }
    case 'connections.details': {
      // Shape of the engine's per-mailbox card details (volume = [messages, bytes]).
      const out: Record<string, unknown> = {};
      for (const c of state.connections) {
        out[c.id] = {
          volume: [1284, 412_000_000],
          host: c.email.endsWith('@emayler.email') ? 'imap.emayler.com' : 'imap.example.com',
          oauth: false,
          lastSync: Date.now() - 4 * 60_000,
          active: c.id === state.defaultConnectionId,
          name: c.name ?? undefined,
          status: 'active',
        };
      }
      return out;
    }
    case 'connections.storage': {
      const out: Record<string, unknown> = {};
      for (const c of state.connections) {
        out[c.id] = { messages: 1284, mailBytes: 96_000_000, cacheBytes: 300_000_000, indexBytes: 16_000_000, localBytes: 0, totalBytes: 412_000_000, clearableBytes: 280_000_000 };
      }
      return out;
    }
    case 'connections.clearCache':
      return { freedBytes: 280_000_000 };
    case 'connections.prefs':
      return {
        mailboxName: '',
        mailboxColor: '',
        defaultEmailAlias: '',
        personalSignature: 'Sent from OpenMayl',
        newMailNotifications: 'all',
      };
    case 'connections.savePrefs':
      return { success: true };
    case 'connections.syncNow':
      return { complete: true };
    case 'connections.removalSummary':
      return { accounts: 1, drafts: 0, sends: 0 };
    case 'connections.imap.enabled':
      return { enabled: true };
    case 'connections.imap.discover': {
      const email = typeof input.email === 'string' ? input.email : 'you@example.com';
      const domain = email.split('@')[1] ?? 'example.com';
      if (domain === 'emayler.com' || domain === 'emayler.email') {
        return {
          source: 'preset',
          provider: 'Emayler',
          imap: { host: 'imap.emayler.com', port: 993, security: 'tls', username: email },
          smtp: { host: 'smtp.emayler.com', port: 465, security: 'tls', username: email },
          username: 'email',
          serverSavesSent: false,
          note: 'Enter the email address and mailbox password you already use for Emayler — your @emayler.email address or a custom-domain mailbox.',
          helpUrl: 'https://emayler.com',
        };
      }
      return {
        source: 'guess',
        imap: { host: 'imap.' + domain, port: 993, security: 'tls', username: email },
        smtp: { host: 'smtp.' + domain, port: 465, security: 'tls', username: email },
        username: 'email',
        serverSavesSent: false,
      };
    }
    case 'connections.imap.test':
      return { imap: { ok: true }, smtp: { ok: true } };
    case 'connections.imap.create': {
      const email = typeof input.email === 'string' ? input.email : 'robin@example.com';
      const id = 'conn-imap-' + Date.now();
      state.connections.push({
        id,
        email,
        name: typeof input.name === 'string' ? input.name : null,
        picture: null,
        createdAt: new Date(),
        providerId: 'imap',
      });
      if (!state.defaultConnectionId) state.defaultConnectionId = id;
      return { id, created: true };
    }
    case 'connections.imap.settings': {
      const id = String(input.connectionId ?? '');
      const connection = state.connections.find((c) => c.id === id) ?? defaultConnection();
      const email = connection?.email ?? 'robin@example.com';
      return {
        email,
        name: connection?.name ?? null,
        authMethod: 'password',
        oauthProvider: null,
        status: 'connected',
        serverSavesSent: false,
        imap: { host: 'imap.example.com', port: 993, security: 'tls', username: email },
        smtp: { host: 'smtp.example.com', port: 465, security: 'tls', username: email },
      };
    }
    case 'labels.list':
      return clone(state.labels);
    case 'labels.create': {
      const id = 'label-' + Date.now();
      state.labels.push({
        id,
        name: typeof input.name === 'string' ? input.name : 'Label',
        color: (input.color as { backgroundColor: string; textColor: string } | undefined) ?? {
          backgroundColor: '',
          textColor: '',
        },
        type: 'user',
      } as (typeof mockLabels)[number]);
      return undefined;
    }
    case 'labels.update': {
      const label = state.labels.find((l) => l.id === input.id);
      if (label) {
        if (typeof input.name === 'string') label.name = input.name;
        if (input.color) label.color = input.color as typeof label.color;
        if (typeof input.type === 'string') label.type = input.type;
      }
      return undefined;
    }
    case 'labels.delete':
      state.labels = state.labels.filter((l) => l.id !== input.id);
      return undefined;
    case 'templates.list':
      return { templates: clone(state.templates) };
    case 'templates.create': {
      const template = {
        id: 'template-' + Date.now(),
        userId: 'local-user',
        name: typeof input.name === 'string' ? input.name : 'Template',
        subject: typeof input.subject === 'string' ? input.subject : '',
        body: typeof input.body === 'string' ? input.body : '',
        to: Array.isArray(input.to) ? (input.to as string[]) : null,
        cc: Array.isArray(input.cc) ? (input.cc as string[]) : null,
        bcc: Array.isArray(input.bcc) ? (input.bcc as string[]) : null,
        createdAt: new Date(),
        updatedAt: new Date(),
      };
      state.templates.unshift(template);
      return { template };
    }
    case 'templates.delete':
      state.templates = state.templates.filter((t) => t.id !== input.id);
      return { success: true };
    case 'notes.list': {
      const threadId = String(input.threadId ?? '');
      return { notes: clone(state.notes.get(threadId) ?? []) };
    }
    case 'notes.create': {
      const threadId = String(input.threadId ?? '');
      const list = state.notes.get(threadId) ?? [];
      const now = new Date();
      const note: AnyRecord = {
        id: 'note-' + Date.now(),
        userId: 'local-user',
        threadId,
        content: typeof input.content === 'string' ? input.content : '',
        color: typeof input.color === 'string' ? input.color : 'default',
        isPinned: typeof input.isPinned === 'boolean' ? input.isPinned : false,
        order: list.length + 1,
        createdAt: now,
        updatedAt: now,
      };
      list.push(note);
      state.notes.set(threadId, list);
      return { note };
    }
    case 'notes.update': {
      const threadId = typeof (input.data as AnyRecord | undefined)?.threadId === 'string' ? String((input.data as AnyRecord).threadId) : '';
      const list = state.notes.get(threadId) ?? [];
      const note = list.find((n) => n.id === input.noteId);
      if (note) Object.assign(note, input.data as AnyRecord, { updatedAt: new Date() });
      return { note: note ?? null };
    }
    case 'notes.delete': {
      for (const list of state.notes.values()) {
        const index = list.findIndex((n) => n.id === input.noteId);
        if (index !== -1) list.splice(index, 1);
      }
      return { success: true };
    }
    case 'notes.reorder': {
      const updates = Array.isArray(input.notes) ? (input.notes as AnyRecord[]) : [];
      for (const list of state.notes.values()) {
        for (const update of updates) {
          const note = list.find((n) => n.id === update.id);
          if (note) {
            note.order = update.order as number;
            if ('isPinned' in update) note.isPinned = update.isPinned;
          }
        }
      }
      return { success: true };
    }
    case 'categories.defaults':
      return clone(defaultMailCategories);
    case 'user.delete':
      return { success: true, message: '' };
    case 'bimi.getByEmail': {
      const email = typeof input.email === 'string' ? input.email : '';
      return { domain: email.split('@')[1] ?? '', bimiRecord: null, logo: null };
    }
    case 'bimi.getByDomain':
      return { domain: typeof input.domain === 'string' ? input.domain : '', bimiRecord: null, logo: null };
    case 'cookiePreferences.getPreferences':
      return clone(state.cookiePrefs);
    case 'cookiePreferences.updatePreferences': {
      const category = String(input.category ?? '');
      const enabled = input.enabled === true;
      if (category === 'functional') state.cookiePrefs.preferences = enabled;
      else if (category in state.cookiePrefs) {
        (state.cookiePrefs as unknown as AnyRecord)[category] = enabled;
      }
      state.cookiePrefs.necessary = true;
      return clone(state.cookiePrefs);
    }
    case 'cookiePreferences.setLocaleCookie':
      return { success: true };
    case 'ai.compose':
    case 'ai.webSearch':
    case 'ai.generateSearchQuery':
    case 'ai.generateEmailSubject':
      throw new Error('AI is not enabled');
    case 'brain.generateSummary':
      return null;
    case 'brain.getPrompts':
      return {
        [EPrompts.SummarizeMessage]: state.promptOverrides[EPrompts.SummarizeMessage] ?? SummarizeMessage,
        [EPrompts.ReSummarizeThread]: state.promptOverrides[EPrompts.ReSummarizeThread] ?? ReSummarizeThread,
        [EPrompts.SummarizeThread]: state.promptOverrides[EPrompts.SummarizeThread] ?? SummarizeThread,
        [EPrompts.Chat]: state.promptOverrides[EPrompts.Chat] ?? '',
        [EPrompts.Compose]: state.promptOverrides[EPrompts.Compose] ?? '',
      };
    case 'brain.updatePrompt':
      state.promptOverrides[input.promptType as EPrompts] = typeof input.content === 'string' ? input.content : '';
      return { success: true };
    case 'shortcut.update':
      return undefined;
    default:
      throw new Error('mock: unhandled procedure ' + path);
  }
}

export async function mockTrpcTransport(path: string, input: unknown): Promise<unknown> {
  return handle(path, input);
}

export function registerMockMailServer() {
  registerMockTransport(mockTrpcTransport);
}