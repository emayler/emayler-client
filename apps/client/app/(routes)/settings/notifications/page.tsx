import { DesktopAlerts } from '@/components/settings/mac-controls';
import { useUnsavedSettings } from '@/hooks/use-unsaved-settings';
import {
  SettingsGroup,
  primaryButton,
  rowClass,
  rowDescription,
  rowTitle,
  selectTrigger,
  subtleButton,
} from '@/components/settings/settings-ui';
import {
  Form,
  FormControl,
  FormField,
  FormItem,
  FormLabel,
  FormDescription,
} from '@/components/ui/form';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select';
import { SettingsCard } from '@/components/settings/settings-card';
import { zodResolver } from '@hookform/resolvers/zod';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import { useSettings } from '@/hooks/use-settings';
import { useTRPC } from '@/providers/query-provider';
import { useForm } from 'react-hook-form';
import { useEffect, useState } from 'react';
import { m } from '@/paraglide/messages';
import { toast } from 'sonner';
import { Bell } from 'lucide-react';
import { cn } from '@/lib/utils';
import { Button } from '@/components/ui/button';
import * as z from 'zod';

const formSchema = z.object({
  newMailNotifications: z.enum(['none', 'important', 'all']),
});

export default function NotificationsPage() {
  const trpc = useTRPC();
  const queryClient = useQueryClient();
  const { data: settingsData, refetch: refetchSettings } = useSettings();
  const { mutateAsync: saveUserSettings } = useMutation(trpc.settings.save.mutationOptions());
  const [isSaving, setIsSaving] = useState(false);

  const form = useForm<z.infer<typeof formSchema>>({
    resolver: zodResolver(formSchema),
    defaultValues: {
      newMailNotifications: 'all',
    },
  });

  // Hydrate from persisted settings once loaded (value-identical refetches
  // after save are harmless no-ops).
  const persistedLevel = settingsData?.settings?.newMailNotifications;
  useEffect(() => {
    if (persistedLevel) form.reset({ newMailNotifications: persistedLevel });
  }, [persistedLevel, form]);

  useUnsavedSettings((form.formState.isDirty) && !isSaving);

  async function onSubmit(values: z.infer<typeof formSchema>) {
    setIsSaving(true);
    const saved = settingsData?.settings;
    try {
      queryClient.setQueryData(trpc.settings.get.queryKey(), (updater) => {
        if (!updater) return updater;
        return { settings: { ...updater.settings, ...values } };
      });
      await saveUserSettings(values);
      await refetchSettings();
      form.reset(values);
      toast.success(m['common.settings.saved']());
    } catch (error) {
      console.error(error);
      toast.error(m['common.settings.failedToSave']());
      queryClient.setQueryData(trpc.settings.get.queryKey(), (updater) => {
        if (!updater) return updater;
        return saved ? { settings: { ...updater.settings, ...saved } } : updater;
      });
    } finally {
      setIsSaving(false);
    }
  }

  return (
    <SettingsCard
      title={m['navigation.settings.alerts']()}
      description={m['pages.settings.ui.notificationsDescription']()}
      footer={
        <div className="flex w-full justify-between gap-2">
          <Button
            type="button"
            variant="ghost"
            className={subtleButton}
            onClick={() => form.setValue('newMailNotifications', 'all', { shouldDirty: true })}
          >
            {m['pages.settings.ui.resetDefaults']()}
          </Button>
          <Button
            type="submit"
            form="notifications-form"
            disabled={isSaving || !form.formState.isDirty || !settingsData}
            className={primaryButton}
          >
            {isSaving ? m['common.actions.saving']() : m['common.actions.saveChanges']()}
          </Button>
        </div>
      }
    >
      <Form {...form}>
        <form id="notifications-form" onSubmit={form.handleSubmit(onSubmit)}>
          <SettingsGroup>
            <FormField
              control={form.control}
              name="newMailNotifications"
              render={({ field }) => (
                <FormItem data-setting="newMail"
                  className={cn(rowClass, 'flex-col items-stretch md:flex-row md:items-center')}
                >
                  <div className="min-w-0 flex-1 space-y-0.5">
                    <FormLabel className={rowTitle}>{m['pages.settings.ui.newMail']()}</FormLabel>
                    <FormDescription className={rowDescription}>
                      {m['pages.settings.ui.newMailDescription']()}
                    </FormDescription>
                  </div>
                  <Select onValueChange={field.onChange} value={field.value}>
                    <FormControl>
                      <SelectTrigger className={selectTrigger}>
                        <div className="flex min-w-0 items-center gap-2 truncate">
                          <Bell className="text-iconLight dark:text-iconDark shrink-0" />
                          <SelectValue placeholder={m['pages.settings.ui.selectLevel']()} />
                        </div>
                      </SelectTrigger>
                    </FormControl>
                    <SelectContent>
                      <SelectItem value="none" className="text-[13px]">
                        {m['pages.settings.ui.levelNone']()}
                      </SelectItem>
                      <SelectItem value="important" className="text-[13px]">
                        {m['pages.settings.ui.levelImportant']()}
                      </SelectItem>
                      <SelectItem value="all" className="text-[13px]">
                        {m['pages.settings.ui.levelAll']()}
                      </SelectItem>
                    </SelectContent>
                  </Select>
                </FormItem>
              )}
            />
            {/* No marketing toggle: a local-first client has no marketing
                channel to opt into; dead toggles are not presented as working. */}
          </SettingsGroup>
        </form>
      </Form>
    <DesktopAlerts />
    </SettingsCard>
  );
}
