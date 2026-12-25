import { keyboardLayoutMapper } from '../utils/keyboard-layout-map';
import { getKeyCodeFromKey } from '../utils/keyboard-utils';
import { z } from 'zod';

export const shortcutSchema = z.object({
  keys: z.array(z.string()),
  action: z.string(),
  type: z.enum(['single', 'combination', 'sequence']),
  description: z.string(),
  scope: z.string(),
  preventDefault: z.boolean().optional(),
  ignore: z.boolean().optional(),
});

export type Shortcut = z.infer<typeof shortcutSchema>;
export type ShortcutType = Shortcut['type'];

/**
 * Enhanced shortcut type with keyboard layout mapping support
 */
export interface EnhancedShortcut extends Shortcut {
  mappedKeys?: string[];
  displayKeys?: string[];
}

/**
 * Convert key codes to user-friendly display keys using keyboard layout mapping
 */
export function getDisplayKeysForShortcut(shortcut: Shortcut): string[] {
  const detectedLayout = keyboardLayoutMapper.getDetectedLayout();

  return shortcut.keys.map((key) => {
    // Handle special modifiers first
    switch (key.toLowerCase()) {
      case 'mod':
        return navigator.platform.includes('Mac') ? '⌘' : 'Ctrl';
      case 'meta':
        return '⌘';
      case 'ctrl':
      case 'control':
        return 'Ctrl';
      case 'alt':
        return navigator.platform.includes('Mac') ? '⌥' : 'Alt';
      case 'shift':
        return '⇧';
      case 'escape':
        return 'Esc';
      case 'backspace':
        return '⌫';
      case 'enter':
        return '↵';
      case 'space':
        return 'Space';
      case '/':
      case 'slash':
        return shortcut.keys.some((k) => k.toLowerCase() === 'shift') ? '?' : '/';
      default:
        // Use enhanced keyboard layout mapping
        if (detectedLayout?.layout && detectedLayout.layout !== 'qwerty') {
          const keyCode = getKeyCodeFromKey(key);
          const mappedKey = keyboardLayoutMapper.getKeyForCode(keyCode);
          return mappedKey.length === 1 ? mappedKey.toUpperCase() : mappedKey;
        }
        return key.length === 1 ? key.toUpperCase() : key;
    }
  });
}

/**
 * Convert a key string to its corresponding KeyCode
 */

/**
 * Enhance shortcuts with keyboard layout mapping
 */
export function enhanceShortcutsWithMapping(shortcuts: Shortcut[]): EnhancedShortcut[] {
  return shortcuts.map((shortcut) => ({
    ...shortcut,
    displayKeys: getDisplayKeysForShortcut(shortcut),
    mappedKeys: keyboardLayoutMapper.mapKeys(shortcut.keys.map(getKeyCodeFromKey)),
  }));
}

const threadDisplayShortcuts: Shortcut[] = [
  // {
  //   keys: ['i'],
  //   action: 'viewEmailDetails',
  //   type: 'single',
  //   description: 'View email details',
  //   scope: 'thread-display',
  // },
  // {
  //   keys: ['mod', 'p'],
  //   action: 'printEmail',
  //   type: 'combination',
  //   description: 'Print email',
  //   scope: 'thread-display',
  // },
  {
    keys: ['r'],
    action: 'reply',
    type: 'single',
    description: 'Reply to email',
    scope: 'thread-display',
  },
  {
    keys: ['a'],
    action: 'replyAll',
    type: 'single',
    description: 'Reply all',
    scope: 'thread-display',
  },
  {
    keys: ['f'],
    action: 'forward',
    type: 'single',
    description: 'Forward email',
    scope: 'thread-display',
  },
  {
    keys: ['meta', 'backspace'],
    action: 'delete',
    type: 'single',
    description: 'Move to Trash',
    scope: 'thread-display',
  },
  // Thread-pane actions (Gmail parity): while a thread is open the
  // mail-list scope is disabled, so these keys act on the open thread
  // from the thread-display scope instead of doing nothing. r/a keep
  // their thread meanings (reply/reply-all above); form fields still
  // exclude these via react-hotkeys-hook's form-tag filtering.
  {
    keys: ['e'],
    action: 'archiveThread',
    type: 'single',
    description: 'Archive thread',
    scope: 'thread-display',
  },
  {
    keys: ['d'],
    action: 'deleteThread',
    type: 'single',
    description: 'Move thread to Trash',
    scope: 'thread-display',
  },
  {
    keys: ['s'],
    action: 'starThread',
    type: 'single',
    description: 'Star thread',
    scope: 'thread-display',
  },
  {
    keys: ['i'],
    action: 'importantThread',
    type: 'single',
    description: 'Mark thread important',
    scope: 'thread-display',
  },
  {
    keys: ['u'],
    action: 'unreadThread',
    type: 'single',
    description: 'Mark thread unread',
    scope: 'thread-display',
  },
];

const navigation: Shortcut[] = [
  {
    keys: ['g', 'd'],
    action: 'goToDrafts',
    type: 'sequence',
    description: 'Go to drafts',
    scope: 'navigation',
  },
  {
    keys: ['g', 'i'],
    action: 'inbox',
    type: 'sequence',
    description: 'Go to inbox',
    scope: 'navigation',
  },
  {
    keys: ['g', 't'],
    action: 'sentMail',
    type: 'sequence',
    description: 'Go to sent mail',
    scope: 'navigation',
  },
  {
    keys: ['g', 's'],
    action: 'goToSettings',
    type: 'sequence',
    description: 'Go to general settings',
    scope: 'navigation',
  },
  {
    keys: ['g', 'a'],
    action: 'goToArchive',
    type: 'sequence',
    description: 'Go to archive',
    scope: 'navigation',
  },
  {
    keys: ['g', 'b'],
    action: 'goToBin',
    type: 'sequence',
    description: 'Go to trash',
    scope: 'navigation',
  },
  {
    keys: ['g', 'z'],
    action: 'goToSnoozed',
    type: 'sequence',
    description: 'Go to snoozed',
    scope: 'navigation',
  },
  {
    keys: ['g', 'r'],
    action: 'goToStarred',
    type: 'sequence',
    description: 'Go to starred',
    scope: 'navigation',
  },
  {
    keys: ['g', 'h'],
    action: 'goToScheduled',
    type: 'sequence',
    description: 'Go to scheduled',
    scope: 'navigation',
  },
  {
    keys: ['shift', '/'],
    action: 'helpWithShortcuts',
    type: 'combination',
    description: 'Show keyboard shortcuts',
    scope: 'navigation',
  },
];

const globalShortcuts: Shortcut[] = [
  // {
  //   keys: ['?'],
  //   action: 'helpWithShortcuts',
  //   type: 'single',
  //   description: 'Show keyboard shortcuts',
  //   scope: 'global',
  // },
  {
    keys: ['mod', 'z'],
    action: 'undoLastAction',
    type: 'single',
    description: 'Undo last action',
    scope: 'global',
    preventDefault: true,
  },
  {
    keys: ['c'],
    action: 'newEmail',
    type: 'single',
    description: 'Compose new email',
    scope: 'global',
    preventDefault: true,
  },
  {
    keys: ['mod', 'f'],
    action: 'findMail',
    type: 'combination',
    description: 'Search mail',
    scope: 'global',
  },
  {
    keys: ['mod', 'k'],
    action: 'commandPalette',
    type: 'combination',
    description: 'Open command palette',
    scope: 'global',
  },
  {
    keys: ['mod', 'shift', 'f'],
    action: 'clearAllFilters',
    type: 'combination',
    description: 'Clear all filters',
    scope: 'global',
    preventDefault: true,
  },
];

const mailListShortcuts: Shortcut[] = [
  {
    keys: ['r'],
    action: 'markAsRead',
    type: 'single',
    description: 'Mark as read',
    scope: 'mail-list',
  },
  {
    keys: ['u'],
    action: 'markAsUnread',
    type: 'single',
    description: 'Mark as unread',
    scope: 'mail-list',
  },
  {
    keys: ['i'],
    action: 'markAsImportant',
    type: 'single',
    description: 'Mark as important',
    scope: 'mail-list',
  },
  {
    keys: ['a'],
    action: 'bulkArchive',
    type: 'single',
    description: 'Bulk archive',
    scope: 'mail-list',
  },
  {
    keys: ['d'],
    action: 'bulkDelete',
    type: 'single',
    description: 'Bulk delete',
    scope: 'mail-list',
  },
  {
    keys: ['s'],
    action: 'bulkStar',
    type: 'single',
    description: 'Bulk star',
    scope: 'mail-list',
  },
  // {
  //   keys: ['u'],
  //   action: 'bulkUnstar',
  //   type: 'single',
  //   description: 'Bulk unstar',
  //   scope: 'mail-list',
  // },
  // {
  //   keys: [''],
  //   action: 'exitSelectionMode',
  //   type: 'single',
  //   description: 'Exit selection mode',
  //   scope: 'mail-list',
  // },
  // {
  //   keys: ['m'],
  //   action: 'muteThread',
  //   type: 'single',
  //   description: 'Mute thread',
  //   scope: 'mail-list',
  // },
  {
    keys: ['e'],
    action: 'archiveEmail',
    type: 'single',
    description: 'Archive email',
    scope: 'mail-list',
  },
  {
    keys: ['escape'],
    action: 'exitSelectionMode',
    type: 'single',
    description: 'Exit selection mode',
    scope: 'mail-list',
  },
  // {
  //   keys: ['!'],
  //   action: 'markAsSpam',
  //   type: 'single',
  //   description: 'Mark as spam',
  //   scope: 'mail-list',
  // },
  // {
  //   keys: ['v'],
  //   action: 'moveToFolder',
  //   type: 'single',
  //   description: 'Move to folder',
  //   scope: 'mail-list',
  // },

  // {
  //   keys: ['o'],
  //   action: 'expandEmailView',
  //   type: 'single',
  //   description: 'Expand email view',
  //   scope: 'mail-list',
  // },
  // {
  //   keys: ['#'],
  //   action: 'delete',
  //   type: 'single',
  //   description: 'Delete email',
  //   scope: 'mail-list',
  // },
  {
    keys: ['mod', 'a'],
    action: 'selectAll',
    type: 'combination',
    description: 'Select all emails',
    scope: 'mail-list',
    preventDefault: true,
  },
  // {
  //   keys: ['j'],
  //   action: 'scrollDown',
  //   type: 'single',
  //   description: 'Scroll down',
  //   scope: 'mail-list',
  // },
  // {
  //   keys: ['k'],
  //   action: 'scrollUp',
  //   type: 'single',
  //   description: 'Scroll up',
  //   scope: 'mail-list',
  // },
  {
    keys: ['1'],
    action: 'showImportant',
    type: 'single',
    description: 'Show important',
    scope: 'mail-list',
  },
  {
    keys: ['2'],
    action: 'showAllMail',
    type: 'single',
    description: 'Show all mail',
    scope: 'mail-list',
  },
  {
    keys: ['3'],
    action: 'showPersonal',
    type: 'single',
    description: 'Show personal',
    scope: 'mail-list',
  },
  {
    keys: ['4'],
    action: 'showUpdates',
    type: 'single',
    description: 'Show updates',
    scope: 'mail-list',
  },
  {
    keys: ['5'],
    action: 'showPromotions',
    type: 'single',
    description: 'Show promotions',
    scope: 'mail-list',
  },
  {
    keys: ['6'],
    action: 'showUnread',
    type: 'single',
    description: 'Show unread',
    scope: 'mail-list',
  },
];

/**
 * Bindings that are real but live outside the react-hotkeys registry: the
 * native menu (⌘, ⇧⌘L), the sidebar provider (⌘B) and the composer editor
 * (⌘↵, Esc). They are listed so Settings → Shortcuts matches what the app
 * actually does. No hook registers the `app` or `compose` scopes, so these
 * entries are display-only; lib/hotkeys/shortcut-conflicts.test.ts checks
 * them against every live binding.
 */
const appShortcuts: Shortcut[] = [
  {
    keys: ['mod', ','],
    action: 'openSettings',
    type: 'combination',
    description: 'Open settings',
    scope: 'app',
  },
  {
    keys: ['mod', 'n'],
    action: 'newEmail',
    type: 'combination',
    description: 'New message (File menu)',
    scope: 'app',
  },
  {
    keys: ['mod', 'b'],
    action: 'toggleSidebar',
    type: 'combination',
    description: 'Toggle sidebar',
    scope: 'app',
  },
  {
    keys: ['mod', 'shift', 'l'],
    action: 'lockEmayl',
    type: 'combination',
    description: 'Lock OpenMayl',
    scope: 'app',
  },
];

const composeShortcuts: Shortcut[] = [
  {
    keys: ['mod', 'enter'],
    action: 'sendEmail',
    type: 'combination',
    description: 'Send email',
    scope: 'compose',
  },
  {
    keys: ['escape'],
    action: 'closeCompose',
    type: 'single',
    description: 'Close compose (keeps the draft)',
    scope: 'compose',
  },
];

export const keyboardShortcuts: Shortcut[] = [
  ...navigation,
  ...threadDisplayShortcuts,
  ...globalShortcuts,
  ...mailListShortcuts,
  ...appShortcuts,
  ...composeShortcuts,
];

/**
 * Enhanced keyboard shortcuts with layout mapping
 */
export const enhancedKeyboardShortcuts: EnhancedShortcut[] =
  enhanceShortcutsWithMapping(keyboardShortcuts);
