import { SettingsGroup, kbd } from '@/components/settings/settings-ui';
import { SettingsCard } from '@/components/settings/settings-card';
import { formatDisplayKeys, useShortcutCache } from '@/lib/hotkeys/use-hotkey-utils';
import { type Shortcut } from '@/config/shortcuts';
import { m } from '@/paraglide/messages';
import { type ReactNode } from 'react';

const SCOPE_LABEL_KEYS: Record<string, string> = {
  'thread-display': 'pages.settings.shortcuts.scopes.threadDisplay',
  navigation: 'pages.settings.shortcuts.scopes.navigation',
  global: 'pages.settings.shortcuts.scopes.global',
  'mail-list': 'pages.settings.shortcuts.scopes.mailList',
  compose: 'pages.settings.shortcuts.scopes.compose',
  app: 'pages.settings.shortcuts.scopes.app',
};

function shortcutScopeLabel(scope: string): string {
  const key = SCOPE_LABEL_KEYS[scope];
  if (key) {
    const translation: unknown = Reflect.get(m, key);
    if (typeof translation === 'function') return String(translation());
  }
  return m['pages.settings.shortcuts.scopes.other']();
}

export default function ShortcutsPage() {
  const { shortcuts } = useShortcutCache();

  return (
    <SettingsCard
      title={m['pages.settings.shortcuts.title']()}
      description={m['pages.settings.shortcuts.description']()}
    >
      <div className="space-y-6">
        {Object.entries(
          shortcuts.reduce<Record<string, Shortcut[]>>((acc, shortcut) => {
            const scope = shortcut.scope;
            if (!acc[scope]) acc[scope] = [];
            acc[scope].push(shortcut);
            return acc;
          }, {}),
        ).map(([scope, scopedShortcuts]) => (
          <div key={scope} className="space-y-2">
            <h3 className="text-muted-foreground px-1 text-sm">
              {shortcutScopeLabel(scope)}
            </h3>
            <SettingsGroup>
              {scopedShortcuts.map((shortcut) => {
                const translation: unknown = Reflect.get(
                  m,
                  `pages.settings.shortcuts.actions.${shortcut.action}`,
                );
                const actionLabel =
                  typeof translation === 'function'
                    ? String(translation())
                    : m['pages.settings.shortcuts.actions.unknownAction']();

                return (
                  <ShortcutItem
                    key={`${scope}-${shortcut.action}-${shortcut.keys.join('+')}`}
                    keys={shortcut.keys}
                  >
                    {actionLabel}
                  </ShortcutItem>
                );
              })}
            </SettingsGroup>
          </div>
        ))}
      </div>
    </SettingsCard>
  );
}

function ShortcutItem({ children, keys }: { children: ReactNode; keys: string[] }) {
  const displayKeys = formatDisplayKeys(keys);

  return (
    <div className="flex items-center justify-between gap-3 px-4 py-2">
      <span className="min-w-0 truncate text-sm">{children}</span>
      <div className="flex shrink-0 gap-1">
        {displayKeys.map((key) => (
          <kbd key={key} className={kbd}>
            {key}
          </kbd>
        ))}
      </div>
    </div>
  );
}
