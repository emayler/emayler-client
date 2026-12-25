// Copied input/output shapes from the upstream project (apps/server/src/trpc/routes; MIT — copyright notice preserved in LICENSE).
// The contract package defines TYPES ONLY: every resolver throws, the real
// implementation is the link target (Tauri invoke in the Rust shell, or the
// dev-mode mock transport in the client).
import { IGetThreadResponseSchema, IGetThreadsResponseSchema } from './shared/driver/types';
import { EPrompts } from './shared/types';
import { z } from 'zod';
import { initTRPC, TRPCError } from '@trpc/server';
import {
  createDraftData,
  defaultMailCategories,
  mailCategorySchema,
  serializedFileSchema,
  userSettingsSchema,
} from './shared/schemas';
import { shortcutSchema } from './shared/shortcuts';
import type { CookiePreferences } from './shared/cookies';

const t = initTRPC.create({
  // Identity transformer (type-level): the wire format is plain JSON via
  // the Tauri link, but procedure output types must preserve Date fields
  // exactly as upstream's superjson transformer did, so the migrated
  // frontend keeps compiling unchanged. Runtime resolvers are stubs.
  transformer: {
    serialize: (value: unknown) => value,
    deserialize: (value: unknown) => value,
  },
});
export const router = t.router;
const procedure = t.procedure;

function notImplemented(message = 'not-implemented'): never {
  throw new TRPCError({ code: 'INTERNAL_SERVER_ERROR', message });
}

const stubQuery = procedure.query(() => notImplemented());
const stubMutation = procedure.mutation(() => notImplemented());

const senderSchema = z.object({
  name: z.string().optional(),
  email: z.string(),
});

const connectionSchema = z.object({
  id: z.string(),
  email: z.string(),
  name: z.string().nullable(),
  picture: z.string().nullable(),
  createdAt: z.date(),
  providerId: z.string(),
});

const labelColorSchema = z.object({
  backgroundColor: z.string(),
  textColor: z.string(),
});

const labelSchema = z.object({
  id: z.string(),
  name: z.string(),
  color: labelColorSchema.optional(),
  type: z.string(),
});

const emailTemplateSchema = z.object({
  id: z.string(),
  userId: z.string(),
  name: z.string(),
  subject: z.string().nullable(),
  body: z.string().nullable(),
  to: z.array(z.string()).nullable(),
  cc: z.array(z.string()).nullable(),
  bcc: z.array(z.string()).nullable(),
  createdAt: z.date(),
  updatedAt: z.date(),
});

const noteSchema = z.object({
  id: z.string(),
  userId: z.string(),
  threadId: z.string(),
  content: z.string(),
  color: z.string(),
  isPinned: z.boolean().nullable(),
  order: z.number(),
  createdAt: z.date(),
  updatedAt: z.date(),
});

const parsedDraftSchema = z.object({
  id: z.string(),
  fromEmail: z.string().optional(),
  threadId: z.string().optional(),
  inReplyTo: z.string().optional(),
  references: z.string().optional(),
  to: z.array(z.string()).optional(),
  subject: z.string().optional(),
  content: z.string().optional(),
  rawMessage: z.object({ internalDate: z.string().nullable().optional() }).optional(),
  cc: z.array(z.string()).optional(),
  bcc: z.array(z.string()).optional(),
  attachments: z
    .array(
      z.object({
        filename: z.string(),
        mimeType: z.string(),
        size: z.number(),
        body: z.string(),
        headers: z.array(z.object({ name: z.string(), value: z.string() })).optional(),
      }),
    )
    .optional(),
});

const syncStatusSchema = z.object({
  importedThreads: z.number(),
  remainingThreads: z.number().optional(),
  pendingImports: z.number(),
  blockedImports: z.number(),
  queuedChanges: z.number(),
  confirmingChanges: z.number(),
  blockedChanges: z.number(),
  // Additive engine fields: permanent dead-letter outbox count and the latest
  // dead entry's error, surfaced in the sync status indicator.
  failedOutbox: z.number().optional(),
  lastOutboxError: z.string().nullable().optional(),
  paused: z.boolean(),
  reason: z.string().nullable(),
  retryAt: z.number(),
  backfillResumeAt: z.number().optional(),
  reconciling: z.boolean(),
  /** Folder labels still on their first download; `*` before folders are known. */
  downloading: z.array(z.string()).optional(),
  quota: z.object({ retryAt: z.number() }).nullable().optional(),
});

const serverSchema = z.object({
  host: z.string(),
  port: z.number(),
  security: z.enum(['tls', 'starttls', 'plain']),
  username: z.string(),
});

const imapSettingsInput = z.object({
  email: z.string(),
  name: z.string().optional(),
  password: z.string(),
  imap: serverSchema,
  smtp: serverSchema,
  serverSavesSent: z.boolean().optional(),
});

const cookiePreferencesSchema: z.ZodType<CookiePreferences> = z.object({
  necessary: z.boolean(),
  analytics: z.boolean(),
  marketing: z.boolean(),
  preferences: z.boolean(),
});

const bimiOutputSchema = z.object({
  domain: z.string(),
  bimiRecord: z
    .object({
      version: z.string().optional(),
      logoUrl: z.string().optional(),
      authorityUrl: z.string().optional(),
    })
    .nullable(),
  logo: z
    .object({
      url: z.string(),
      svgContent: z.string(),
    })
    .nullable(),
});

export const mailRouter = router({
  syncStatus: procedure.output(syncStatusSchema).query(() => notImplemented()),
  get: procedure
    .input(z.object({ id: z.string() }))
    .output(IGetThreadResponseSchema)
    .query(() => notImplemented()),
  count: procedure
    .output(
      z.array(
        z.object({
          count: z.number().optional(),
          label: z.string().optional(),
        }),
      ),
    )
    .query(() => notImplemented()),
  listThreads: procedure
    .input(
      z.object({
        folder: z.string().optional().default('inbox'),
        q: z.string().optional().default(''),
        maxResults: z.number().optional().default(50),
        cursor: z.string().optional().default(''),
        labelIds: z.array(z.string()).optional().default([]),
      }),
    )
    .output(IGetThreadsResponseSchema)
    .query(() => notImplemented()),
  listUnifiedInbox: procedure
    .input(
      z.object({
        maxResults: z.number().int().min(1).max(50).optional().default(50),
        cursor: z.string().optional().default(''),
      }),
    )
    .output(
      z.object({
        threads: z.array(
          IGetThreadsResponseSchema.shape.threads.element.extend({ connectionId: z.string() }),
        ),
        connections: z.array(
          z.object({
            id: z.string(),
            email: z.string(),
            name: z.string().nullable(),
            picture: z.string().nullable(),
            providerId: z.string(),
          }),
        ),
        failedConnectionIds: z.array(z.string()),
        nextPageToken: z.string().nullable(),
      }),
    )
    .query(() => notImplemented()),
  markAsRead: procedure
    .input(z.object({ ids: z.string().array() }))
    .output(z.void())
    .mutation(() => notImplemented()),
  markAsUnread: procedure
    .input(z.object({ ids: z.string().array() }))
    .output(z.void())
    .mutation(() => notImplemented()),
  markAsImportant: procedure
    .input(z.object({ ids: z.string().array() }))
    .output(z.void())
    .mutation(() => notImplemented()),
  modifyLabels: procedure
    .input(
      z.object({
        threadId: z.string().array(),
        addLabels: z.string().array().optional().default([]),
        removeLabels: z.string().array().optional().default([]),
      }),
    )
    .output(z.void())
    .mutation(() => notImplemented()),
  toggleStar: procedure
    .input(z.object({ ids: z.string().array(), starred: z.boolean().optional() }))
    .output(z.void())
    .mutation(() => notImplemented()),
  toggleImportant: procedure
    .input(z.object({ ids: z.string().array(), important: z.boolean().optional() }))
    .output(z.void())
    .mutation(() => notImplemented()),
  bulkStar: procedure
    .input(z.object({ ids: z.string().array() }))
    .output(z.void())
    .mutation(() => notImplemented()),
  bulkMarkImportant: procedure
    .input(z.object({ ids: z.string().array() }))
    .output(z.void())
    .mutation(() => notImplemented()),
  bulkUnstar: procedure
    .input(z.object({ ids: z.string().array() }))
    .output(z.void())
    .mutation(() => notImplemented()),
  bulkUnmarkImportant: procedure
    .input(z.object({ ids: z.string().array() }))
    .output(z.void())
    .mutation(() => notImplemented()),
  deleteAllSpam: procedure
    .output(
      z.object({
        success: z.boolean(),
        message: z.string(),
        queued: z.boolean().optional(),
        count: z.number().optional(),
        error: z.string().optional(),
      }),
    )
    .mutation(() => notImplemented()),
  send: procedure
    .input(
      z.object({
        to: z.array(senderSchema),
        subject: z.string(),
        message: z.string(),
        attachments: z.array(serializedFileSchema).optional().default([]),
        headers: z.record(z.string(), z.string()).optional().default({}),
        cc: z.array(senderSchema).optional(),
        bcc: z.array(senderSchema).optional(),
        threadId: z.string().optional(),
        fromEmail: z.string().optional(),
        draftId: z.string().optional(),
        isForward: z.boolean().optional(),
        originalMessage: z.string().optional(),
        replyToMessageId: z.string().optional(),
        forwardAttachments: z
          .array(z.object({ filename: z.string(), size: z.number().optional() }))
          .optional(),
        // Account the message was composed from, captured at Send. Wins over
        // whichever mailbox is active when the request is handled.
        accountId: z.string().optional(),
        // Undo-send window: the engine holds the queued message this long
        // (visible in Outbox) before its outbox worker delivers it.
        sendDelaySeconds: z.number().int().min(0).optional(),
        // Scheduled send (ISO 8601). The engine keeps the message in Outbox,
        // across restarts, and never sends it before this time.
        sendAt: z.string().optional(),
      }),
    )
    .output(
      z.object({
        success: z.boolean(),
        outboxId: z.union([z.string(), z.number()]).optional(),
        // End of the undo window (ISO 8601 UTC), rounded up by the engine: the countdown
        // runs to this instant and the worker never releases the message before it.
        holdUntil: z.string().nullable().optional(),
        // Effective (clamped) undo delay.
        sendDelaySeconds: z.number().optional(),
        // Canonical UTC time a scheduled send will go out.
        scheduledFor: z.string().nullable().optional(),
      }),
    )
    .mutation(() => notImplemented()),
  delete: procedure
    .input(z.object({ id: z.string() }))
    .output(z.void())
    .mutation(() => notImplemented()),
  bulkDelete: procedure
    .input(z.object({ ids: z.string().array() }))
    .output(z.void())
    .mutation(() => notImplemented()),
  deletePermanent: procedure
    .input(z.object({ ids: z.string().array() }))
    .output(z.object({ success: z.boolean() }))
    .mutation(() => notImplemented()),
  emptyTrash: procedure
    .output(z.object({ count: z.number() }))
    .mutation(() => notImplemented()),
  /** The untouched message, base64; null when it can no longer be found. */
  getOriginal: procedure
    .input(z.object({ messageId: z.string() }))
    .output(z.object({ raw: z.string().nullable() }))
    .query(() => notImplemented()),
  bulkArchive: procedure
    .input(z.object({ ids: z.string().array() }))
    .output(z.void())
    .mutation(() => notImplemented()),
  bulkMute: procedure
    .input(z.object({ ids: z.string().array() }))
    .output(z.void())
    .mutation(() => notImplemented()),
  getEmailAliases: procedure
    // The active account when none is named.
    .input(z.object({ accountId: z.string() }).optional())
    .output(
      z.array(
        z.object({
          email: z.string(),
          name: z.string().optional(),
          aliasProvider: z.string().optional(),
          accountId: z.string().optional(),
          expiresAt: z.number().nullable().optional(),
          primary: z.boolean().optional(),
        }),
      ),
    )
    .query(() => notImplemented()),
  snoozeThreads: procedure
    .input(z.object({ ids: z.string().array(), wakeAt: z.string() }))
    .output(z.void())
    .mutation(() => notImplemented()),
  unsnoozeThreads: procedure
    .input(z.object({ ids: z.array(z.string().min(1)).nonempty() }))
    .output(z.void())
    .mutation(() => notImplemented()),
  getMessageAttachments: procedure
    .input(z.object({ messageId: z.string() }))
    .output(
      z.array(
        z.object({
          filename: z.string(),
          mimeType: z.string(),
          size: z.number(),
          attachmentId: z.string(),
          headers: z.array(z.object({ name: z.string(), value: z.string() })),
          body: z.string(),
        }),
      ),
    )
    .query(() => notImplemented()),
  processEmailContent: procedure
    .input(
      z.object({
        html: z.string(),
        shouldLoadImages: z.boolean(),
        theme: z.enum(['light', 'dark']),
      }),
    )
    .output(z.object({ processedHtml: z.string(), hasBlockedImages: z.boolean() }))
    .mutation(() => notImplemented()),
});

export const draftsRouter = router({
  create: procedure
    .input(createDraftData)
    .output(
      z.object({
        id: z.string().optional().nullable(),
        success: z.boolean().optional(),
        error: z.string().optional(),
      }),
    )
    .mutation(() => notImplemented()),
  get: procedure
    // accountId: open a draft under the account it belongs to (undo-send restores it there
    // even when another mailbox is active now).
    .input(z.object({ id: z.string(), accountId: z.string().optional() }))
    .output(parsedDraftSchema)
    .query(() => notImplemented()),
  forThread: procedure
    .input(z.object({ threadId: z.string() }))
    .output(z.array(z.object({ draftId: z.string(), messageId: z.string() })))
    .query(() => notImplemented()),
  delete: procedure
    .input(z.object({ id: z.string(), accountId: z.string().optional() }))
    .output(z.object({ success: z.boolean() }))
    .mutation(() => notImplemented()),
  // Drafts-folder row delete (single and bulk): discards every draft behind the
  // rows (thread ids or draft ids) without moving the replied-to conversation.
  deleteRows: procedure
    .input(z.object({ ids: z.string().array() }))
    .output(z.object({ success: z.boolean(), count: z.number(), ids: z.string().array() }))
    .mutation(() => notImplemented()),
  list: procedure
    .input(
      z.object({
        q: z.string().optional(),
        maxResults: z.number().optional(),
        pageToken: z.string().optional(),
      }),
    )
    .output(
      z.object({
        threads: z.array(
          z.object({
            id: z.string(),
            historyId: z.string().nullable(),
            $raw: z.unknown().optional(),
          }),
        ),
        nextPageToken: z.string().nullable(),
      }),
    )
    .query(() => notImplemented()),
});

export const settingsRouter = router({
  get: procedure.output(z.object({ settings: userSettingsSchema })).query(() => notImplemented()),
  save: procedure
    .input(userSettingsSchema.partial())
    .output(z.object({ success: z.boolean() }))
    .mutation(() => notImplemented()),
});

const imapRouter = router({
  enabled: procedure.output(z.object({ enabled: z.boolean() })).query(() => notImplemented()),
  discover: procedure
    .input(z.object({ email: z.string() }))
    .output(
      z.object({
        source: z.enum(['preset', 'autoconfig', 'srv', 'guess']),
        provider: z.string().optional(),
        imap: z.object({
          host: z.string(),
          port: z.number(),
          security: z.enum(['tls', 'starttls', 'plain']),
          username: z.string(),
        }),
        smtp: z.object({
          host: z.string(),
          port: z.number(),
          security: z.enum(['tls', 'starttls', 'plain']),
          username: z.string(),
        }),
        username: z.enum(['email', 'localpart']),
        serverSavesSent: z.boolean(),
        note: z.string().optional(),
        helpUrl: z.string().optional(),
        oauthProvider: z.enum(['google', 'microsoft']).optional(),
      }),
    )
    .query(() => notImplemented()),
  test: procedure
    .input(imapSettingsInput)
    .output(
      z.object({
        imap: z.object({
          ok: z.boolean(),
          error: z.string().optional(),
          kind: z.string().optional(),
        }),
        smtp: z.object({
          ok: z.boolean(),
          error: z.string().optional(),
          kind: z.string().optional(),
        }),
      }),
    )
    .mutation(() => notImplemented()),
  create: procedure
    .input(imapSettingsInput)
    .output(z.object({ id: z.string(), created: z.boolean() }))
    .mutation(() => notImplemented()),
  settings: procedure
    .input(z.object({ connectionId: z.string() }))
    .output(
      z.object({
        email: z.string(),
        name: z.string().nullable(),
        authMethod: z.string(),
        oauthProvider: z.string().nullable(),
        status: z.string(),
        serverSavesSent: z.boolean(),
        imap: serverSchema,
        smtp: serverSchema,
      }),
    )
    .query(() => notImplemented()),
});

export const connectionsRouter = router({
  imap: imapRouter,
  list: procedure
    .output(z.object({ connections: z.array(connectionSchema), disconnectedIds: z.array(z.string()) }))
    .query(() => notImplemented()),
  setDefault: procedure
    .input(z.object({ connectionId: z.string() }))
    .output(z.void())
    .mutation(() => notImplemented()),
  delete: procedure
    .input(z.object({ connectionId: z.string() }))
    .output(z.void())
    .mutation(() => notImplemented()),
  getDefault: procedure.output(connectionSchema.nullable()).query(() => notImplemented()),
});

export const labelsRouter = router({
  list: procedure.output(z.array(labelSchema)).query(() => notImplemented()),
  create: procedure
    .input(z.object({ name: z.string(), color: labelColorSchema.default({ backgroundColor: '', textColor: '' }) }))
    .output(z.void())
    .mutation(() => notImplemented()),
  update: procedure
    .input(
      z.object({
        id: z.string(),
        name: z.string(),
        type: z.string().optional(),
        color: labelColorSchema.optional(),
      }),
    )
    .output(z.void())
    .mutation(() => notImplemented()),
  delete: procedure
    .input(z.object({ id: z.string() }))
    .output(z.void())
    .mutation(() => notImplemented()),
});

export const templatesRouter = router({
  list: procedure.output(z.object({ templates: z.array(emailTemplateSchema) })).query(() => notImplemented()),
  create: procedure
    .input(
      z.object({
        name: z.string().min(1),
        subject: z.string().default(''),
        body: z.string().default(''),
        to: z.array(z.string()).optional(),
        cc: z.array(z.string()).optional(),
        bcc: z.array(z.string()).optional(),
      }),
    )
    .output(z.object({ template: emailTemplateSchema }))
    .mutation(() => notImplemented()),
  delete: procedure
    .input(z.object({ id: z.string() }))
    .output(z.object({ success: z.boolean() }))
    .mutation(() => notImplemented()),
});

export const notesRouter = router({
  list: procedure
    .input(z.object({ threadId: z.string() }))
    .output(z.object({ notes: z.array(noteSchema) }))
    .query(() => notImplemented()),
  create: procedure
    .input(
      z.object({
        threadId: z.string(),
        content: z.string(),
        color: z.string().optional().default('default'),
        isPinned: z.boolean().optional().default(false),
      }),
    )
    .output(z.object({ note: noteSchema }))
    .mutation(() => notImplemented()),
  update: procedure
    .input(
      z.object({
        noteId: z.string(),
        data: z
          .object({
            threadId: z.string(),
            content: z.string(),
            color: z.string().optional().default('default'),
            isPinned: z.boolean().optional().default(false),
          })
          .partial(),
      }),
    )
    .output(z.object({ note: noteSchema.nullable() }))
    .mutation(() => notImplemented()),
  delete: procedure
    .input(z.object({ noteId: z.string() }))
    .output(z.object({ success: z.boolean() }))
    .mutation(() => notImplemented()),
  reorder: procedure
    .input(
      z.object({
        notes: z.array(
          z.object({
            id: z.string(),
            order: z.number(),
            isPinned: z.boolean().optional().nullable(),
          }),
        ),
      }),
    )
    .output(z.object({ success: z.boolean() }))
    .mutation(() => notImplemented()),
});

export const categoriesRouter = router({
  // defaultMailCategories is kept referenced so the contract surface stays
  // anchored to the copied shared schemas; the resolver is a stub.
  defaults: procedure
    .output(z.array(mailCategorySchema))
    .query(() => {
      void defaultMailCategories;
      return notImplemented();
    }),
});

export const userRouter = router({
  delete: procedure
    .output(z.object({ success: z.boolean(), message: z.string() }))
    .mutation(() => notImplemented()),
});

export const bimiRouter = router({
  getByEmail: procedure
    .input(z.object({ email: z.string() }))
    .output(bimiOutputSchema)
    .query(() => notImplemented()),
  getByDomain: procedure
    .input(z.object({ domain: z.string().min(1) }))
    .output(bimiOutputSchema)
    .query(() => notImplemented()),
});

export const cookiePreferencesRouter = router({
  getPreferences: procedure.output(cookiePreferencesSchema).query(() => notImplemented()),
  updatePreferences: procedure
    .input(
      z.object({
        category: z.enum(['necessary', 'functional', 'analytics', 'marketing']),
        enabled: z.boolean(),
      }),
    )
    .output(cookiePreferencesSchema)
    .mutation(() => notImplemented()),
  setLocaleCookie: procedure
    .input(z.object({ locale: z.string() }))
    .output(z.object({ success: z.boolean() }))
    .mutation(() => notImplemented()),
});

const aiDisabled = () => {
  throw new TRPCError({ code: 'INTERNAL_SERVER_ERROR', message: 'AI is not enabled' });
};

export const aiRouter = router({
  compose: procedure
    .input(
      z.object({
        prompt: z.string(),
        emailSubject: z.string().optional(),
        to: z.array(z.string()).optional(),
        cc: z.array(z.string()).optional(),
        threadMessages: z
          .array(
            z.object({
              from: z.string(),
              to: z.array(z.string()),
              cc: z.array(z.string()).optional(),
              subject: z.string(),
              body: z.string(),
            }),
          )
          .optional()
          .default([]),
    }))
    .output(z.object({ newBody: z.string() }))
    .mutation(() => aiDisabled()),
  webSearch: procedure
    .input(z.object({ query: z.string() }))
    .output(
      z.object({
        text: z.string(),
        sources: z.array(
          z.object({
            id: z.string(),
            sourceType: z.literal('url'),
            url: z.string(),
            title: z.string(),
          }),
        ),
      }),
    )
    .mutation(() => aiDisabled()),
  generateSearchQuery: procedure
    .input(z.object({ query: z.string() }))
    .output(z.object({ query: z.string() }))
    .mutation(() => aiDisabled()),
  generateEmailSubject: procedure
    .input(z.object({ message: z.string() }))
    .output(z.object({ subject: z.string() }))
    .mutation(() => aiDisabled()),
});

export const brainRouter = router({
  generateSummary: procedure
    .input(z.object({ threadId: z.string() }))
    .output(z.object({ data: z.object({ short: z.string() }) }).nullable())
    .query(() => aiDisabled()),
  getPrompts: procedure
    .output(z.record(z.nativeEnum(EPrompts), z.string()))
    .query(() => notImplemented()),
  updatePrompt: procedure
    .input(z.object({ promptType: z.nativeEnum(EPrompts), content: z.string() }))
    .output(z.object({ success: z.boolean() }))
    .mutation(() => notImplemented()),
});

export const shortcutRouter = router({
  update: procedure
    .input(z.object({ shortcuts: z.array(shortcutSchema) }))
    .output(z.void())
    .mutation(() => notImplemented()),
});

// Account-scoped offline outbox: sends/moves that failed or whose delivery
// is unconfirmed, with safe user-driven recovery (retry / restore draft).
// `kind`/`status` stay plain strings so the Rust engine's exact tokens
// (queued/failed/dead/uncertain, send/move/appendSent/...) flow through
// without a contract change; the client normalizes them for display.
const outboxEntrySchema = z.object({
  id: z.union([z.string(), z.number()]),
  kind: z.string(),
  status: z.string(),
  subject: z.string().nullable().optional(),
  error: z.string().nullable().optional(),
  canRetry: z.boolean(),
  nextAttemptAt: z.string().nullish(),
  canRestoreDraft: z.boolean(),
  // True while a send is still inside its undo window.
  held: z.boolean().optional(),
  // A user-scheduled send (send later): waiting for `nextAttemptAt`.
  scheduled: z.boolean().optional(),
});

export const outboxRouter = router({
  list: procedure
    .input(z.object({ accountId: z.string() }))
    .output(z.array(outboxEntrySchema))
    .query(() => notImplemented()),
  retry: procedure
    .input(
      z.object({
        accountId: z.string(),
        id: z.union([z.string(), z.number()]),
        // Only set from the explicit uncertain-resend confirmation; the
        // backend requires it to requeue an uncertain entry.
        acknowledgeUncertain: z.boolean().optional(),
      }),
    )
    .output(z.object({ success: z.boolean() }))
    .mutation(() => notImplemented()),
  restoreDraft: procedure
    .input(z.object({ accountId: z.string(), id: z.union([z.string(), z.number()]) }))
    .output(z.object({ draftId: z.string() }))
    .mutation(() => notImplemented()),
  // Undo send: only while the entry is still inside its undo window.
  undoSend: procedure
    .input(z.object({ accountId: z.string(), id: z.union([z.string(), z.number()]) }))
    .output(z.object({ draftId: z.string() }))
    .mutation(() => notImplemented()),
  // Scheduled sends that went out after their time (OpenMayl was closed or
  // asleep) since the last call; each is announced once.
  takeScheduledLate: procedure
    .input(z.void())
    .output(z.object({ count: z.number() }))
    .mutation(() => notImplemented()),
  // Ends the undo window now (the outbox worker delivers it).
  sendNow: procedure
    .input(z.object({ accountId: z.string(), id: z.union([z.string(), z.number()]) }))
    .output(z.object({ success: z.boolean() }))
    .mutation(() => notImplemented()),
});

export const appRouter = router({
  ai: aiRouter,
  bimi: bimiRouter,
  brain: brainRouter,
  categories: categoriesRouter,
  connections: connectionsRouter,
  cookiePreferences: cookiePreferencesRouter,
  drafts: draftsRouter,
  labels: labelsRouter,
  mail: mailRouter,
  notes: notesRouter,
  outbox: outboxRouter,
  shortcut: shortcutRouter,
  settings: settingsRouter,
  templates: templatesRouter,
  user: userRouter,
});

export type AppRouter = typeof appRouter;

export type { CookiePreferences };
export { stubMutation as _stubMutation, stubQuery as _stubQuery };