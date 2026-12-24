import { m } from '@/paraglide/messages';
import { useActiveConnection } from '@/hooks/use-connections';
import { useEmailAliases } from '@/hooks/use-email-aliases';
import { useSettings } from '@/hooks/use-settings';
import { useUnsavedSettings } from '@/hooks/use-unsaved-settings';
import { useTRPC } from '@/providers/query-provider';
import { useMutation } from '@tanstack/react-query';
import { useState } from 'react';
import { preferredSender } from '@/lib/sender';
import { changedFields, withoutSubmitted } from '@/lib/settings-dirty';
import { Button } from '@/components/ui/button';
import { InstantSetting } from '@/components/settings/instant-setting';
import { SettingsCard } from '@/components/settings/settings-card';
import { SettingsGroup, rowClass, primaryButton, selectTrigger } from '@/components/settings/settings-ui';
import { toast } from 'sonner';

export default function Composing() {
  const { data } = useActiveConnection();
  // Staged edits are kept per account, so switching the active account doesn't drop them.
  const [staged, setStaged] = useState<Record<string, Record<string, string>>>({});
  const id = data?.id ?? '';
  const otherDirty = Object.entries(staged).some(([key, value]) => key !== id && Object.keys(value).length > 0);
  return <MailboxForm key={id} email={data?.email} otherDirty={otherDirty}
    changes={staged[id] ?? {}}
    setChanges={(next) => setStaged((all) => ({ ...all, [id]: typeof next === 'function' ? next(all[id] ?? {}) : next }))} />;
}
type Staged = Record<string, string>;
function MailboxForm({ email, otherDirty, changes, setChanges }: {
  email?: string;
  otherDirty: boolean;
  changes: Staged;
  setChanges: (next: Staged | ((current: Staged) => Staged)) => void;
}) {
  const { data, refetch } = useSettings();
  const { data: aliases, isLoading, isError } = useEmailAliases();
  const trpc = useTRPC();
  const save = useMutation(trpc.settings.save.mutationOptions());
  const set = setChanges;
  const saved = data?.settings;
  const savedFrom = preferredSender(saved?.defaultEmailAlias, aliases);
  // A field only counts as edited while it differs from the saved value.
  const edits = changedFields(changes, {
    defaultEmailAlias: savedFrom,
    personalSignature: saved?.personalSignature ?? '',
    undoSeconds: String(saved?.undoSeconds ?? '5'),
  });
  const dirty = Object.keys(edits).length > 0;
  useUnsavedSettings((dirty && !save.isPending) || otherDirty);
  return <SettingsCard title={m['navigation.settings.composing']()} description={email ? m['pages.settings.ui.composingDescription']({ email }) : m['pages.settings.ui.loadingAccount']()}
    footer={<Button className={primaryButton} disabled={!dirty || !email || !saved || save.isPending} onClick={async () => {
      try {
        await save.mutateAsync(edits);
        const refreshed = await refetch();
        // Keep what was typed while saving; only clear once fresh data is in.
        if (!refreshed.isError) set((current) => withoutSubmitted(current, edits));
        toast.success(m['common.settings.saved']());
      }
      catch { toast.error(m['common.settings.failedToSave']()); }
    }}>{m['common.actions.saveChanges']()}</Button>}>
    <SettingsGroup>
      <label className={rowClass} data-setting="defaultFrom"><span className="flex-1 text-sm">{m['pages.settings.connections.card.defaultFrom']()}</span>
        <select className={selectTrigger} disabled={!aliases?.length} value={changes.defaultEmailAlias ?? savedFrom}
          onChange={e => set(c => ({...c,defaultEmailAlias:e.target.value}))}>
          {!aliases?.length && <option>{isLoading ? m['common.actions.loading']() : isError ? m['pages.settings.ui.unavailable']() : email}</option>}
          {aliases?.map(a => <option key={a.email} disabled={a.expiresAt != null && a.expiresAt <= Date.now()}>{a.email}</option>)}
        </select>
      </label>
      <label className="block space-y-2 px-4 py-3 text-sm" data-setting="signature">{m['pages.createEmail.signature.title']()}
        <textarea className="mt-2 block w-full rounded-lg bg-background p-3" rows={4} maxLength={2000}
          placeholder={m['pages.settings.ui.signaturePlaceholder']()}
          value={changes.personalSignature ?? saved?.personalSignature ?? ''} onChange={e => set(c => ({...c, personalSignature:e.target.value}))}/>
      </label>
    </SettingsGroup>
    <SettingsGroup>
      <label className={rowClass} data-setting="undoSend"><span className="flex-1 text-sm">{m['pages.settings.ui.undoSend']()}</span>
        <select className={selectTrigger} value={changes.undoSeconds ?? saved?.undoSeconds ?? '5'}
          onChange={e => set(c => ({...c, undoSeconds:e.target.value}))}>
          {[0,5,10,20].map(n => <option key={n} value={n}>{n ? m['pages.settings.ui.undoSeconds']({ count: n }) : m['pages.settings.ui.undoOff']()}</option>)}
        </select>
      </label>
    </SettingsGroup>
    <InstantSetting anchor="sentVia" name="emaylSignature" title={m['pages.settings.ui.sentViaTitle']()} description={m['pages.settings.ui.sentViaDescription']()} />
  </SettingsCard>;
}
