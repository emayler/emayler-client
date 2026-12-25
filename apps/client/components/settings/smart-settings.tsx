import { useSmartMail } from '@/hooks/use-smart-mail';
import { m } from '@/paraglide/messages';
import { profiles, type ProfileScope, type Feature, type Mode } from '@/lib/smart-mail';
import { useSetAtom } from 'jotai';
import { useState } from 'react';
import {
  BellRing,
  Inbox,
  ListMinus,
  PenLine,
  Send,
  SpellCheck,
  Sunrise,
} from 'lucide-react';
import { Segments } from './ai-segments';
import { surface } from './settings-ui';
import { featureText } from '@/lib/ai-labels';

const icons = {
  briefing: Sunrise,
  inbox: Inbox,
  follow: Send,
  promises: BellRing,
  lists: ListMinus,
  style: PenLine,
  proof: SpellCheck,
};
const groups: ['writing' | 'reading' | 'follow', Feature[]][] = [
  ['writing', ['proof', 'style']],
  ['reading', ['briefing', 'inbox']],
  ['follow', ['follow', 'promises', 'lists']],
];
const groupTitle = (group: 'writing' | 'reading' | 'follow') =>
  group === 'writing'
    ? m['pages.settings.smart.groupWriting']()
    : group === 'reading'
      ? m['pages.settings.smart.groupReading']()
      : m['pages.settings.smart.groupFollow']();
const modeChoices = (): readonly (readonly [Mode, string])[] => [
  ['off', m['pages.settings.smart.modeOff']()],
  ['manual', m['pages.settings.smart.modeManual']()],
  ['auto', m['pages.settings.smart.modeAuto']()],
];
export function SmartSettings({ active }: { active: ProfileScope }) {
  const [editing, setEditing] = useState<ProfileScope>(active);
  const { get, set, account, email, style } = useSmartMail(editing);
  const save = useSetAtom(profiles);
  if (!account) return null;
  const cloud = editing === 'cloud';
  return (
    <section className="space-y-4 text-sm">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="min-w-0">
          <h2 className="text-base font-semibold">{m['pages.settings.smart.title']()}</h2>
          <p className="text-muted-foreground truncate">{email}</p>
        </div>
        <Segments<ProfileScope>
          label={m['pages.settings.smart.editFor']()}
          choices={[
            ['apple', m['pages.settings.smart.providerApple']()],
            ['cloud', m['pages.settings.smart.providerCloud']()],
          ]}
          value={editing}
          onChange={setEditing}
        />
      </div>
      <p className="text-muted-foreground leading-relaxed" role="status">
        {editing !== active && (
          <strong className="text-foreground font-medium">
            {m['pages.settings.smart.editingSaved']()}{' '}
          </strong>
        )}
        {cloud
          ? m['pages.settings.smart.cloudShared']()
          : m['pages.settings.smart.appleLocal']()}{' '}
        {m['pages.settings.smart.onRequestHint']()}
      </p>
      {groups.map(([group, items]) => (
        <div
          key={group}
          className={surface + ' ai-feature-list space-y-4 p-4'}
        >
          <h3 className="font-semibold">{groupTitle(group)}</h3>
          {items.map((key) => {
            const Icon = icons[key];
            const [label, description] = featureText(key);
            const selected = get(key);
            return (
              <div key={key} className="ai-feature-row">
                <div className="flex min-w-0 items-start gap-3">
                  <Icon aria-hidden className="text-muted-foreground mt-0.5 size-[17px] shrink-0" />
                  <div>
                    <p className="font-medium">{label}</p>
                    <p className="text-muted-foreground mt-0.5 leading-snug">{description}</p>
                    {key === 'style' && style && (
                      <button
                        type="button"
                        className="mt-1 text-blue-600 dark:text-blue-400"
                        onClick={() =>
                          save((prev) => {
                            const next = { ...prev };
                            delete next[account];
                            return next;
                          })
                        }
                      >
                        {m['pages.settings.smart.forgetStyle']()}
                      </button>
                    )}
                  </div>
                </div>
                <Segments<Mode>
                  label={label}
                  choices={modeChoices()}
                  value={selected}
                  onChange={(next) => set(key, next)}
                  compact
                />
              </div>
            );
          })}
          {group === 'writing' && cloud && get('proof') === 'auto' && (
            <p className="rounded-xl bg-amber-500/10 px-3 py-2 leading-relaxed text-amber-900 dark:text-amber-200">
              {m['pages.settings.smart.sendWarning']()}
            </p>
          )}
        </div>
      ))}
      <p className="text-muted-foreground leading-relaxed">
        {m['pages.settings.smart.autoNote']()}
      </p>
    </section>
  );
}
