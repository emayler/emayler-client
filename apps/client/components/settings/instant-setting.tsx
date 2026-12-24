import { m } from '@/paraglide/messages';
import { useSettings } from '@/hooks/use-settings';
import { useTRPC } from '@/providers/query-provider';
import { useMutation } from '@tanstack/react-query';
import { Switch } from '@/components/ui/switch';
import { SettingsGroup, rowClass, rowTitle, rowDescription } from './settings-ui';
import { toast } from 'sonner';

export function InstantSetting({ name, title, description, anchor }: {
  name: 'alertSound' | 'nightQuiet' | 'mailboxAiOff' | 'autoRead' | 'animations' | 'emaylSignature'; title: string; description: string; anchor?: string;
}) {
  const { data, refetch } = useSettings();
  const trpc = useTRPC();
  const save = useMutation(trpc.settings.save.mutationOptions());
  return <SettingsGroup><label className={rowClass} data-setting={anchor}>
    <span className="flex-1"><span className={rowTitle}>{title}</span>
      <span className={'block ' + rowDescription}>{description}</span></span>
    <Switch aria-label={title} checked={!!data?.settings[name]} disabled={!data || save.isPending}
      onCheckedChange={checked => save.mutate({ [name]: checked }, {
        onSuccess: () => void refetch(), onError: () => toast.error(m['common.settings.failedToSave']()),
      })} />
  </label></SettingsGroup>;
}
