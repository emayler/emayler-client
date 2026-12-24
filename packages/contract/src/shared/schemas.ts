// Copied from the upstream project (apps/server; MIT — copyright notice preserved in LICENSE)
import { z } from 'zod';

export const serializedFileSchema = z.object({
  name: z.string(),
  type: z.string(),
  size: z.number(),
  lastModified: z.number(),
  base64: z.string(),
});

export const deserializeFiles = async (serializedFiles: z.infer<typeof serializedFileSchema>[]) => {
  return await Promise.all(
    serializedFiles.map((data) => {
      const file = Buffer.from(data.base64, 'base64');
      const blob = new Blob([file], { type: data.type });
      const newFile = new File([blob], data.name, {
        type: data.type,
        lastModified: data.lastModified,
      });
      return newFile;
    }),
  );
};

export const createDraftData = z.object({
  to: z.string(),
  cc: z.string().optional(),
  bcc: z.string().optional(),
  subject: z.string(),
  message: z.string(),
  attachments: z.array(serializedFileSchema).optional(),
  id: z.string().nullable(),
  threadId: z.string().nullable(),
  fromEmail: z.string().nullable(),
  // Threading for reply drafts, so the draft is a real reply (and can be matched back to the
  // message it answers when the thread is reopened).
  inReplyTo: z.string().optional(),
  references: z.string().optional(),
  replyToMessageId: z.string().optional(),
  isForward: z.boolean().optional(),
  /** Set by the server's automatic drafting; never by the client. */
  isEmaylSuggestion: z.boolean().optional(),
  /** Save under this account instead of the active one (a draft restored by undo-send). */
  accountId: z.string().optional(),
});

export type CreateDraftData = z.infer<typeof createDraftData>;

export const mailCategorySchema = z.object({
  id: z.enum(['Important', 'All Mail', 'Personal', 'Promotions', 'Updates', 'Unread']),
  name: z.string(),
  searchValue: z.string(),
  order: z.number().int(),
  icon: z.string().optional(),
  isDefault: z.boolean().optional().default(false),
});

export type MailCategory = z.infer<typeof mailCategorySchema>;

export const defaultMailCategories: MailCategory[] = [
  {
    id: 'Important',
    name: 'Important',
    searchValue: 'is:important NOT is:sent NOT is:draft',
    order: 0,
    icon: 'Lightning',
    isDefault: false,
  },
  {
    id: 'All Mail',
    name: 'All Mail',
    searchValue: 'NOT is:draft (is:inbox OR (is:sent AND to:me))',
    order: 1,
    icon: 'Mail',
    isDefault: true,
  },
  {
    id: 'Personal',
    name: 'Personal',
    searchValue: 'is:personal NOT is:sent NOT is:draft',
    order: 2,
    icon: 'User',
    isDefault: false,
  },
  {
    id: 'Promotions',
    name: 'Promotions',
    searchValue: 'is:promotions NOT is:sent NOT is:draft',
    order: 3,
    icon: 'Tag',
    isDefault: false,
  },
  {
    id: 'Updates',
    name: 'Updates',
    searchValue: 'is:updates NOT is:sent NOT is:draft',
    order: 4,
    icon: 'Bell',
    isDefault: false,
  },
  {
    id: 'Unread',
    name: 'Unread',
    searchValue: 'is:unread NOT is:sent NOT is:draft',
    order: 5,
    icon: 'ScanEye',
    isDefault: false,
  },
];

const categoriesSchema = z.array(mailCategorySchema).superRefine((cats, ctx) => {
  const orders = cats.map((c) => c.order);
  if (new Set(orders).size !== orders.length) {
    ctx.addIssue({
      code: z.ZodIssueCode.custom,
      message: 'Each mail category must have a unique order number',
    });
  }

  const defaultCount = cats.filter((c) => c.isDefault).length;
  if (defaultCount !== 1) {
    ctx.addIssue({
      code: z.ZodIssueCode.custom,
      message: 'Exactly one mail category must be set as default',
    });
  }
});

export const aiLabelSchema = z.object({
  name: z.string().trim().min(1).max(60),
  usecase: z.string().trim().max(300),
});

export const MAX_AI_LABELS = 32;

/** Background AI on new mail (Pro). Summaries also gate on-open summaries. */
export const aiSettingsSchema = z.object({
  /**
   * Master switch. When true every AI feature is off for the user (chat, compose,
   * search, summaries, background workflows, MCP, voice), regardless of the
   * per-feature toggles below, which are kept so re-enabling restores them.
   */
  disabled: z.boolean().default(true),
  summaries: z.boolean().default(true),
  autoLabels: z.boolean().default(true),
  replyDrafts: z.boolean().default(false),
  /** Labels auto-labeling chooses from. Absent means topics learned from the inbox. */
  labels: z
    .array(aiLabelSchema)
    .max(MAX_AI_LABELS)
    .refine(
      (labels) => new Set(labels.map((l) => l.name.toLowerCase())).size === labels.length,
      'Label names must be unique',
    )
    .optional(),
});

export type AiSettings = z.infer<typeof aiSettingsSchema>;

export const defaultAiSettings: AiSettings = {
  disabled: true,
  summaries: true,
  autoLabels: true,
  replyDrafts: false,
};

export const appearanceSchema = z.object({
  accent: z
    .preprocess(
      // Accents saved before the palette matched the web app.
      (value) => ({ indigo: 'blue', rose: 'orange', teal: 'mist' })[String(value)] ?? value,
      z.enum(['blue', 'graphite', 'slate', 'mist', 'green', 'orange', 'violet']),
    )
    .catch('blue'),
  density: z.enum(['compact', 'standard', 'roomy']).catch('standard'),
  listText: z.enum(['standard', 'medium', 'large']).catch('standard'),
  typeface: z.enum(['geist', 'system']).catch('geist'),
  avatars: z.boolean().catch(true),
  previews: z.boolean().catch(true),
  dimRead: z.boolean().catch(true),
  folderCounts: z.boolean().catch(true),
  readerWidth: z.enum(['narrow', 'standard', 'wide', 'full']).catch('standard'),
  composeSide: z.enum(['left', 'right']).catch('right'),
  composeSize: z.enum(['compact', 'standard', 'large']).catch('standard'),
});
export type MailAppearance = z.infer<typeof appearanceSchema>;
export const defaultAppearance = appearanceSchema.parse({});

export const userSettingsSchema = z.object({
  appearance: appearanceSchema.optional(),
  language: z.string(),
  timezone: z.string(),
  dynamicContent: z.boolean().optional(),
  externalImages: z.boolean(),
  customPrompt: z.string().default(''),
  isOnboarded: z.boolean().optional(),
  trustedSenders: z.string().array().optional(),
  colorTheme: z.enum(['light', 'dark', 'system']).default('system'),
  emaylSignature: z.boolean().default(false),
  categories: categoriesSchema.optional(),
  defaultEmailAlias: z.string().optional(),
  desktopAlerts: z.boolean().optional(),
  nightQuiet: z.boolean().optional(),
  alertSound: z.boolean().optional(),
  notificationPreview: z.enum(['hidden', 'sender', 'details']).optional(),
  mailboxAiOff: z.boolean().optional(),
  undoSeconds: z.enum(['0','5','10','20']).optional(),
  personalSignature: z.string().max(2000).optional(),
  mailboxColor: z.string().optional(),
  mailboxName: z.string().max(100).optional(),
  imageCompression: z.enum(['low', 'medium', 'original']).default('medium'),
  autoRead: z.boolean().default(true),
  animations: z.boolean().default(true),
  // Sidebar frost tint preference (0-100). Mapped per-theme to a clamped
  // --sidebar-glass alpha in globals.css (see --sidebar-opacity).
  sidebarOpacity: z.number().min(0).max(100).default(50),
  newMailNotifications: z.enum(['none', 'important', 'all']).default('all'),
  ai: aiSettingsSchema.default(defaultAiSettings),
});

export type UserSettings = z.infer<typeof userSettingsSchema>;

export const defaultUserSettings: UserSettings = {
  language: 'en',
  timezone: 'UTC',
  dynamicContent: false,
  externalImages: false,
  customPrompt: '',
  trustedSenders: [],
  isOnboarded: false,
  colorTheme: 'system',
  emaylSignature: false,
  autoRead: true,
  defaultEmailAlias: '',
  categories: defaultMailCategories,
  imageCompression: 'medium',
  animations: true,
  sidebarOpacity: 50,
  newMailNotifications: 'all',
  ai: defaultAiSettings,
};
