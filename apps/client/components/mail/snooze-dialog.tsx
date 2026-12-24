import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from '@/components/ui/dialog';
import { formatInTimeZone } from 'date-fns-tz';
import { isValidTimezone, useMailTimezone, zonedWallClockToDate } from '@/lib/timezones';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { useState } from 'react';
import { toast } from 'sonner';
import { m } from '@/paraglide/messages';

type SnoozeDialogProps = {
  trigger?: React.ReactElement;
  /** Defaults are the snooze wording; other callers (send later) pass their own. */
  title?: string;
  description?: string;
  confirmLabel?: string;
  onConfirm: (wakeAt: Date) => void;
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
};

export function SnoozeDialog({
  trigger,
  title,
  description,
  confirmLabel,
  onConfirm,
  open: controlledOpen,
  onOpenChange,
}: SnoozeDialogProps) {
  const [uncontrolledOpen, setUncontrolledOpen] = useState(false);
  const open = controlledOpen !== undefined ? controlledOpen : uncontrolledOpen;
  const setOpen = onOpenChange ?? setUncontrolledOpen;
  const mailTimezone = useMailTimezone();
  const timeZoneLabel = isValidTimezone(mailTimezone) ? mailTimezone : 'UTC';
  const now = new Date();
  const defaultDate = formatInTimeZone(now, timeZoneLabel, 'yyyy-MM-dd');
  const defaultTime = formatInTimeZone(now, timeZoneLabel, 'HH:mm');

  const [date, setDate] = useState<string>(defaultDate);
  const [time, setTime] = useState<string>(defaultTime);

  const handleSubmit = () => {
    // The picked wall-clock time is in the mail timezone (Settings → General).
    // A time that does not exist there (DST gap) is rejected, not shifted.
    const wakeDate = zonedWallClockToDate(date || defaultDate, time || defaultTime, timeZoneLabel);

    if (!wakeDate || wakeDate.getTime() <= Date.now()) {
      toast.error(m['common.toasts.chooseFutureDateTime']());
      return;
    }

    onConfirm(wakeDate);
    setOpen(false);
  };

  return (
    <Dialog open={open} onOpenChange={setOpen}>
      {trigger && <DialogTrigger asChild>{trigger}</DialogTrigger>}
      <DialogContent className="max-w-sm">
        <DialogHeader>
          <DialogTitle>{title ?? m['common.app.snoozeUntil']()}</DialogTitle>
          <DialogDescription>
            {description ?? m['common.app.snoozeDescription']()}
          </DialogDescription>
        </DialogHeader>
        <div className="flex flex-col gap-4 py-2">
          <label className="text-sm font-medium">
            {m['common.mailDisplay.date']()}
            <Input
              className="mt-1.5"
              type="date"
              min={defaultDate}
              value={date}
              onChange={(e) => setDate(e.target.value)}
            />
          </label>
          <label className="text-sm font-medium">
            {m['common.app.time']()}{' '}
            <span className="text-muted-foreground text-sm font-normal">({timeZoneLabel})</span>
            <Input className="mt-1.5" type="time" value={time} onChange={(e) => setTime(e.target.value)} />
          </label>
        </div>
        <DialogFooter className="flex justify-end gap-2">
          <Button variant="ghost" onClick={() => setOpen(false)}>
            {m['common.actions.cancel']()}
          </Button>
          <Button onClick={handleSubmit}>{confirmLabel ?? m['common.app.snooze']()}</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
