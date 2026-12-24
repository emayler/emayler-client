import { m } from '@/paraglide/messages';
import type { SearchableSetting } from '@/lib/settings-search';

/**
 * Every individually searchable setting. `id` is the `data-setting` attribute
 * on the row that is scrolled to and focused after a result is chosen; a test
 * checks each id exists in the settings UI, so no result can be a dead end.
 * Text comes from paraglide, so matching follows the active language.
 */
type Entry = { id: string; page: string; label: () => string; also?: (() => string)[] };

const ENTRIES: Entry[] = [
  { id: 'startup', page: 'general', label: () => m['pages.settings.ui.startup'](), also: [() => m['pages.settings.ui.startupInbox'](), () => m['pages.settings.ui.startupUnified'](), () => m['pages.settings.ui.startupDrafts']()] },
  { id: 'language', page: 'general', label: () => m['pages.settings.general.language']() },
  { id: 'timezone', page: 'general', label: () => m['pages.settings.general.timezone']() },
  { id: 'autoRead', page: 'reading', label: () => m['pages.settings.ui.autoReadTitle'](), also: [() => m['pages.settings.ui.autoReadDescription']()] },
  { id: 'defaultFrom', page: 'composing', label: () => m['pages.settings.connections.card.defaultFrom']() },
  { id: 'signature', page: 'composing', label: () => m['pages.createEmail.signature.title']() },
  { id: 'undoSend', page: 'composing', label: () => m['pages.settings.ui.undoSend']() },
  { id: 'sentVia', page: 'composing', label: () => m['pages.settings.ui.sentViaTitle'](), also: [() => m['pages.settings.ui.sentViaDescription']()] },
  { id: 'vault', page: 'privacy', label: () => m['pages.settings.ui.primaryPassword']() },
  { id: 'externalImages', page: 'privacy', label: () => m['pages.settings.privacy.externalImages'](), also: [() => m['pages.settings.privacy.trustedSenders'](), () => m['pages.settings.ui.imagesLink']()] },
  { id: 'lock', page: 'privacy', label: () => m['pages.settings.ui.lockTitle'](), also: [() => m['pages.settings.ui.lockNow']()] },
  { id: 'theme', page: 'appearance', label: () => m['pages.settings.appearance.theme']() },
  { id: 'sidebarOpacity', page: 'appearance', label: () => m['pages.settings.ui.sidebarOpacity']() },
  { id: 'animations', page: 'appearance', label: () => m['pages.settings.general.animations']() },
  { id: 'accent', page: 'appearance', label: () => m['pages.settings.ui.accentColor']() },
  { id: 'typeface', page: 'appearance', label: () => m['pages.settings.ui.appFont']() },
  { id: 'folderCounts', page: 'appearance', label: () => m['pages.settings.ui.folderCounts']() },
  { id: 'density', page: 'appearance', label: () => m['pages.settings.ui.rowSpacing']() },
  { id: 'listText', page: 'appearance', label: () => m['pages.settings.ui.listText']() },
  { id: 'avatars', page: 'appearance', label: () => m['pages.settings.ui.avatars']() },
  { id: 'previews', page: 'appearance', label: () => m['pages.settings.ui.previews']() },
  { id: 'dimRead', page: 'appearance', label: () => m['pages.settings.ui.dimRead']() },
  { id: 'readerWidth', page: 'appearance', label: () => m['pages.settings.ui.readingWidth']() },
  { id: 'composeSide', page: 'appearance', label: () => m['pages.settings.ui.composerPosition']() },
  { id: 'composeSize', page: 'appearance', label: () => m['pages.settings.ui.composerSize']() },
  { id: 'newMail', page: 'notifications', label: () => m['pages.settings.ui.newMail'](), also: [() => m['pages.settings.ui.levelNone'](), () => m['pages.settings.ui.levelImportant'](), () => m['pages.settings.ui.levelAll']()] },
  { id: 'macAlerts', page: 'notifications', label: () => m['pages.settings.ui.macTitle']() },
  { id: 'alertSound', page: 'notifications', label: () => m['pages.settings.ui.soundTitle']() },
  { id: 'nightQuiet', page: 'notifications', label: () => m['pages.settings.ui.quietTitle']() },
  { id: 'updates', page: 'about', label: () => m['common.toasts.updates'](), also: [() => m['common.toasts.checkForUpdates'](), () => m['common.toasts.autoCheckGithub']()] },
  { id: 'diagnostics', page: 'about', label: () => m['pages.settings.ui.diagnostics'](), also: [() => m['pages.settings.ui.saveReport']()] },
  { id: 'tempViews', page: 'about', label: () => m['pages.settings.ui.tempViews'](), also: [() => m['pages.settings.ui.clearViews']()] },
  { id: 'welcome', page: 'about', label: () => m['pages.settings.ui.welcome']() },
];

/** Settings that only render conditionally land on the row that controls them. */
export const SETTING_FALLBACK: Record<string, string> = { alertSound: 'macAlerts', nightQuiet: 'macAlerts' };

/** Every searchable setting id; the anchor test and the highlight hook share it. */
export const SETTING_IDS = ENTRIES.map((e) => e.id);

export function settingEntries(pageTitle: (page: string) => string): SearchableSetting[] {
  return ENTRIES.map((e) => ({
    id: e.id,
    page: `/settings/${e.page}`,
    pageTitle: pageTitle(e.page),
    label: e.label(),
    terms: (e.also ?? []).map((t) => t()),
  }));
}
