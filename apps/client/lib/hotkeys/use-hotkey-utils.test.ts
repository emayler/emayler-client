import { describe, expect, it } from 'vitest';
import { keyboardShortcuts } from '../../config/shortcuts';
import { formatDisplayKeys, formatKeys } from './use-hotkey-utils';

describe('shortcut key formatting', () => {
  it('joins sequence shortcuts with > and chords with +', () => {
    expect(formatKeys(['g', 'i'], 'sequence')).toBe('g>i');
    expect(formatKeys(['g', 'z'], 'sequence')).toBe('g>z');
    expect(formatKeys(['mod', 'k'], 'combination')).toBe('control+k');
    expect(formatKeys(['mod', 'k'], 'combination')).not.toContain('>');
  });

  it('registers Shift+/ as a physical Slash chord', () => {
    expect(formatKeys(['shift', '/'], 'combination')).toBe('shift+slash');
    expect(formatKeys(['shift', '/'], 'combination')).not.toContain('?');
  });

  it('keeps sequence and symbol display keys separate and readable', () => {
    expect(formatDisplayKeys(['g', 'i'])).toEqual(['G', 'I']);
    expect(formatDisplayKeys(['shift', '/'])).toEqual(['⇧', '?']);
  });

  it('handles single keys and empty input', () => {
    expect(formatKeys(['escape'])).toBe('escape');
    expect(formatKeys(['shift', '?'], 'combination')).toBe('shift+?');
    expect(formatKeys([])).toBe('');
    expect(formatKeys(undefined)).toBe('');
  });

  it('registers go-to navigation as sequences, including Snoozed', () => {
    const byAction = new Map(keyboardShortcuts.map((shortcut) => [shortcut.action, shortcut]));
    const expected: Record<string, string> = {
      inbox: 'g>i',
      goToDrafts: 'g>d',
      sentMail: 'g>t',
      goToSettings: 'g>s',
      goToArchive: 'g>a',
      goToBin: 'g>b',
      goToSnoozed: 'g>z',
      goToStarred: 'g>r',
      goToScheduled: 'g>h',
    };
    for (const [action, hotkey] of Object.entries(expected)) {
      const shortcut = byAction.get(action);
      expect(shortcut?.type).toBe('sequence');
      expect(formatKeys(shortcut?.keys, shortcut?.type)).toBe(hotkey);
    }
  });

  it('binds thread-pane actions in the thread-display scope (e archives the open thread)', () => {
    const threadScope = keyboardShortcuts.filter((s) => s.scope === 'thread-display');
    const byAction = new Map(threadScope.map((s) => [s.action, s]));
    // Gmail parity while a thread is open: e/d/s/i/u act on that thread
    // (the mail-list scope is disabled then, so these must live here).
    expect(formatKeys(byAction.get('archiveThread')?.keys)).toBe('e');
    expect(formatKeys(byAction.get('deleteThread')?.keys)).toBe('d');
    expect(formatKeys(byAction.get('starThread')?.keys)).toBe('s');
    expect(formatKeys(byAction.get('importantThread')?.keys)).toBe('i');
    expect(formatKeys(byAction.get('unreadThread')?.keys)).toBe('u');
    // Reply keys keep their thread meanings and actions stay unique
    // (useShortcuts keys its map by action).
    expect(formatKeys(byAction.get('reply')?.keys)).toBe('r');
    expect(formatKeys(byAction.get('replyAll')?.keys)).toBe('a');
    const actions = threadScope.map((s) => s.action);
    expect(new Set(actions).size).toBe(actions.length);
    // No thread-scope binding may shadow a mail-list navigation key.
    for (const navKey of ['j', 'k', 'arrowup', 'arrowdown', 'escape']) {
      expect(threadScope.some((s) => formatKeys(s.keys) === navKey)).toBe(false);
    }
  });

  it('binds shortcut help to Shift+Slash and lists only the composer real bindings', () => {
    const help = keyboardShortcuts.find((shortcut) => shortcut.action === 'helpWithShortcuts');
    expect(formatKeys(help?.keys, help?.type)).toBe('shift+slash');
    // The compose scope has no react-hotkeys hook; it lists the editor's own ⌘↵ and Esc.
    expect(
      keyboardShortcuts.filter((shortcut) => shortcut.scope === 'compose').map((s) => s.action),
    ).toEqual(['sendEmail', 'closeCompose']);
  });
});
