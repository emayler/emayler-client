import { useRemovalSummary, RemovalSummary } from '@/components/settings/removal-summary';
import { composing } from '@/lib/compose-dock';
import { useAtomValue } from 'jotai';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from '@/components/ui/dialog';
import {
  IconTile,
  SettingsGroup,
  SettingsRow,
  destructiveButton,
  field as field_,
} from '@/components/settings/settings-ui';
import { Form, FormControl, FormDescription, FormField, FormItem } from '@/components/ui/form';
import { SettingsCard } from '@/components/settings/settings-card';
import { useSession, signOut } from '@/lib/auth-client';
import { zodResolver } from '@hookform/resolvers/zod';
import { useTRPC } from '@/providers/query-provider';
import { useMutation } from '@tanstack/react-query';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { AlertTriangle } from 'lucide-react';
import { cn } from '@/lib/utils';

import { useForm } from 'react-hook-form';
import { m } from '@/paraglide/messages';
import { clear } from 'idb-keyval';
import { useState } from 'react';
import { toast } from 'sonner';
import * as z from 'zod';

const CONFIRMATION_TEXT = 'RESET';

const formSchema = z.object({
  confirmText: z.string().refine((val) => val === CONFIRMATION_TEXT, {
    message: m['pages.settings.dangerZone.confirmation'](),
  }),
});

function ResetEmaylDialog() {
  const [isOpen, setIsOpen] = useState(false);
  const summary = useRemovalSummary(isOpen);
  const busy = useAtomValue(composing);
  const blocked = busy || !summary.data || summary.isFetching || summary.isError;

  const trpc = useTRPC();
  const { refetch } = useSession();
  const { mutateAsync: deleteAccount, isPending } = useMutation(trpc.user.delete.mutationOptions());

  const form = useForm<z.infer<typeof formSchema>>({
    resolver: zodResolver(formSchema),
    defaultValues: {
      confirmText: '' as 'RESET',
    },
  });

  async function onSubmit(values: z.infer<typeof formSchema>) {
    if (blocked || isPending) return;
    if (values.confirmText !== CONFIRMATION_TEXT)
      return toast.error(m['pages.settings.dangerZone.confirmation']());

    await deleteAccount(void 0, {
      onSuccess: async ({ success, message }) => {
        if (!success) return toast.error(message);
        try {
          for (const key of Object.keys(localStorage)) {
            if (key.startsWith('emayl.') || key.startsWith('emayl:') || key === 'theme') localStorage.removeItem(key);
          }
          await signOut();
          refetch();
          await clear();
        } catch (error) {
          console.error('Failed to reset OpenMayl:', error);
          toast.error(m['pages.settings.dangerZone.error']());
        }
        toast.success(m['pages.settings.dangerZone.deleted']());
        window.location.href = '/';
      },
      onError: (error) => {
        console.error('Failed to reset OpenMayl:', error);
        toast.error(m['pages.settings.dangerZone.error']());
      },
      onSettled: () => form.reset(),
    });
  }

  return (
    <Dialog open={isOpen} onOpenChange={(open) => { if (!isPending) { form.reset(); setIsOpen(open); } }}>
      <DialogTrigger asChild>
        <Button variant="ghost" className={destructiveButton}>
          {m['pages.settings.dangerZone.deleteAccount']()}
        </Button>
      </DialogTrigger>
      <DialogContent className="rounded-2xl">
        <DialogHeader>
          <DialogTitle className="text-[15px]">
            {m['pages.settings.dangerZone.title']()}
          </DialogTitle>
          <DialogDescription className="text-sm">
            {m['pages.settings.dangerZone.description']()}
          </DialogDescription>
        </DialogHeader>

        <div className="mt-2 flex items-center gap-2 rounded-lg border border-danger-border bg-danger-surface px-3 py-2 text-sm text-danger-accent">
          <AlertTriangle className="size-4 shrink-0" />
          <span>{m['pages.settings.dangerZone.warning']()}</span>
        </div>

        <RemovalSummary summary={summary} />
        {busy && <p role="alert">{m['pages.settings.ui.closeDraft']()}</p>}
        <Form {...form}>
          <form onSubmit={form.handleSubmit(onSubmit)} className="mt-2 space-y-2">
            <FormField
              control={form.control}
              name="confirmText"
              render={({ field }) => (
                <FormItem>
                  <FormDescription className="text-sm">
                    {m['pages.settings.dangerZone.confirmation']()}
                  </FormDescription>
                  <FormControl>
                    <Input placeholder={CONFIRMATION_TEXT} className={cn(field_, 'h-8')} {...field} />
                  </FormControl>
                </FormItem>
              )}
            />

            <div className="flex justify-end">
              <Button
                type="submit"
                variant="ghost"
                className={destructiveButton}
                disabled={blocked || isPending || form.watch('confirmText') !== CONFIRMATION_TEXT}
              >
                {isPending
                  ? m['pages.settings.dangerZone.deleting']()
                  : m['pages.settings.dangerZone.deleteAccount']()}
              </Button>
            </div>
          </form>
        </Form>
      </DialogContent>
    </Dialog>
  );
}

export default function DangerPage() {
  return (
    <SettingsCard
      title={m['pages.settings.dangerZone.title']()}
      description={m['pages.settings.dangerZone.description']()}
    >
      <SettingsGroup>
        <SettingsRow
          icon={
            <IconTile className="border-danger-border bg-danger-surface text-danger-accent">
              <AlertTriangle />
            </IconTile>
          }
          title={m['pages.settings.dangerZone.deleteAccount']()}
          description={m['pages.settings.dangerZone.warning']()}
        >
          <ResetEmaylDialog />
        </SettingsRow>
      </SettingsGroup>
    </SettingsCard>
  );
}
