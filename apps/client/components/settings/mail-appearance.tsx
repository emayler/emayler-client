import { SettingsGroup, rowClass, rowTitle } from './settings-ui';
import { accents, rowHeight } from '@/lib/mail-appearance';
import type { MailAppearance } from '@emayl/contract';
import { RadioGroup } from 'radix-ui';
import { Switch } from '@/components/ui/switch';
import { Check } from 'lucide-react';
import { m } from '@/paraglide/messages';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';

const options = {
  typeface: { geist: () => 'Inter', system: () => m['pages.settings.ui.optSystem']() },
  density: { compact: () => m['pages.settings.ui.optCompact'](), standard: () => m['pages.settings.ui.optDefault'](), roomy: () => m['pages.settings.ui.optComfortable']() },
  listText: { standard: () => m['pages.settings.ui.optStandard'](), medium: () => m['pages.settings.ui.optMedium'](), large: () => m['pages.settings.ui.optLarge']() },
  readerWidth: { narrow: () => m['pages.settings.ui.optNarrow'](), standard: () => m['pages.settings.ui.optStandard'](), wide: () => m['pages.settings.ui.optWide'](), full: () => m['pages.settings.ui.optFull']() },
  composeSide: { right: () => m['pages.settings.ui.optBottomRight'](), left: () => m['pages.settings.ui.optBottomLeft']() },
  composeSize: { compact: () => m['pages.settings.ui.optCompact'](), standard: () => m['pages.settings.ui.optStandard'](), large: () => m['pages.settings.ui.optLarge']() },
} as const;

export function MailAppearanceControls({
  value,
  update,
  disabled,
}: {
  value: MailAppearance;
  update: (value: MailAppearance) => void;
  disabled: boolean;
}) {
  function choice(name: keyof typeof options, label: string) {
    return (
      <label data-setting={name} className={rowClass + ' flex-wrap justify-between'}>
        <span className={rowTitle}>{label}</span>
        <Select
          disabled={disabled}
          value={value[name]}
          onValueChange={(next) => update({ ...value, [name]: next })}
        >
          <SelectTrigger aria-label={label} className="bg-background h-10 w-auto max-w-full rounded-xl border-0 px-3 text-sm shadow-none sm:w-44">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {Object.entries(options[name]).map(([id, title]) => (
              <SelectItem key={id} value={id}>
                {title()}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      </label>
    );
  }

  function toggle(name: 'avatars' | 'previews' | 'dimRead' | 'folderCounts', label: string) {
    return (
      <div data-setting={name} className={rowClass + ' justify-between'}>
        <label htmlFor={name} className={rowTitle}>
          {label}
        </label>
        <Switch
          id={name}
          checked={value[name]}
          disabled={disabled}
          onCheckedChange={(checked) => update({ ...value, [name]: checked })}
        />
      </div>
    );
  }

  return (
    <>
      <SettingsGroup>
        <div data-setting="accent" className={rowClass + ' flex-wrap justify-between'}>
          <span className={rowTitle}>{m['pages.settings.ui.accentColor']()}</span>
          <RadioGroup.Root
            aria-label={m['pages.settings.ui.accentColor']()}
            orientation="horizontal"
            disabled={disabled}
            value={value.accent}
            onValueChange={(accent) =>
              update({ ...value, accent: accent as MailAppearance['accent'] })
            }
            className="flex flex-wrap gap-2"
          >
            {Object.entries(accents).map(([color, hex]) => (
              <RadioGroup.Item
                key={color}
                value={color}
                aria-label={color}
                title={color}
                style={{ backgroundColor: hex }}
                className="grid size-7 place-items-center rounded-full text-on-accent outline-offset-2 focus-visible:outline-2"
              >
                <RadioGroup.Indicator>
                  <Check size={16} strokeWidth={3} />
                </RadioGroup.Indicator>
              </RadioGroup.Item>
            ))}
          </RadioGroup.Root>
        </div>
        {choice('typeface', m['pages.settings.ui.appFont']())}
        {toggle('folderCounts', m['pages.settings.ui.folderCounts']())}
      </SettingsGroup>
      <h2 className="text-sm font-semibold">{m['pages.settings.ui.messageList']()}</h2>
      <SettingsGroup>
        <div aria-label="Inbox preview" className="p-3">
          {['Maya Chen', 'Design team'].map((name, index) => (
            <div
              key={name}
              style={{ height: rowHeight(value.density), fontSize: 'var(--list-size)' }}
              className={
                'flex items-center gap-3 rounded-xl px-3 ' +
                (index
                  ? value.dimRead
                    ? 'text-secondary-text'
                    : ''
                  : 'bg-selected-row')
              }
            >
              <span
                className={
                  'size-2 shrink-0 rounded-full ' +
                  (index ? 'bg-muted-foreground/40' : 'bg-[var(--mail-accent)]')
                }
              />
              {value.avatars && (
                <span className="grid size-8 shrink-0 place-items-center rounded-full bg-[var(--mail-accent)]/15 text-sm font-semibold">
                  {name[0]}
                </span>
              )}
              <div className="min-w-0 flex-1 leading-tight">
                <div className="flex items-center justify-between gap-2">
                  <span className={'truncate ' + (index ? '' : 'font-semibold')}>{name}</span>
                  <span
                    className={
                      'shrink-0 text-xs ' +
                      (index && value.dimRead ? '' : 'text-muted-foreground')
                    }
                  >
                    {index ? 'Yesterday' : '9:41 AM'}
                  </span>
                </div>
                <div className="mt-0.5 truncate">
                  {index ? 'Project files' : 'Lunch on Friday?'}
                  {value.previews && (
                    <span className={index && value.dimRead ? '' : 'text-muted-foreground'}>
                      {index ? ' · Here are the updated files' : ' · Does noon work for you?'}
                    </span>
                  )}
                </div>
              </div>
            </div>
          ))}
        </div>
        {choice('density', m['pages.settings.ui.rowSpacing']())}
        {choice('listText', m['pages.settings.ui.listText']())}
        {toggle('avatars', m['pages.settings.ui.avatars']())}
        {toggle('previews', m['pages.settings.ui.previews']())}
        {toggle('dimRead', m['pages.settings.ui.dimRead']())}
      </SettingsGroup>
      <h2 className="text-sm font-semibold">{m['pages.settings.ui.readingWriting']()}</h2>
      <SettingsGroup>
        {choice('readerWidth', m['pages.settings.ui.readingWidth']())}
        {choice('composeSide', m['pages.settings.ui.composerPosition']())}
        {choice('composeSize', m['pages.settings.ui.composerSize']())}
      </SettingsGroup>
    </>
  );
}
