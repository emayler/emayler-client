import { labelDot } from '@/lib/label-color';
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from '@/components/ui/dialog';
import {
  Form,
  FormControl,
  FormField,
  FormItem,
  FormLabel,
  FormMessage,
} from '@/components/ui/form';
import { LABEL_COLORS } from '@/lib/label-colors';
import type { Label as LabelType } from '@/types';
import { Button } from '@/components/ui/button';
import { Label } from '@/components/ui/label';
import { Input } from '@/components/ui/input';
import { useState, useEffect } from 'react';
import { useForm } from 'react-hook-form';
import { m } from '@/paraglide/messages';

interface LabelDialogProps {
  trigger?: React.ReactNode;
  onSuccess?: () => void;
  editingLabel?: LabelType | null;
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
  onSubmit: (data: LabelType) => Promise<void>;
}

export function LabelDialog({
  trigger,
  onSuccess,
  editingLabel,
  open,
  onOpenChange,
  onSubmit,
}: LabelDialogProps) {
  const [isOpen, setIsOpen] = useState(false);
  const isControlled = open !== undefined;
  const dialogOpen = isControlled ? open : isOpen;
  const setDialogOpen = isControlled ? onOpenChange! : setIsOpen;

  const form = useForm<LabelType>({
    defaultValues: {
      name: '',
      color: {
        backgroundColor: '',
        textColor: '',
      },
    },
  });

  const formColor = form.watch('color');

  // Reset form when editingLabel changes or dialog opens
  useEffect(() => {
    if (dialogOpen) {
      if (editingLabel) {
        form.reset({
          name: editingLabel.name,
          color: editingLabel.color || { backgroundColor: '#E2E2E2', textColor: '#000000' },
        });
      } else {
        form.reset({
          name: '',
          color: { backgroundColor: '#E2E2E2', textColor: '#000000' },
        });
      }
    }
  }, [dialogOpen, editingLabel, form]);

  const handleSubmit = async (data: LabelType) => {
    await onSubmit(data);
    handleClose();
    onSuccess?.();
  };

  const handleClose = () => {
    setDialogOpen(false);
    form.reset({
      name: '',
      color: { backgroundColor: '#E2E2E2', textColor: '#000000' },
    });
  };

  return (
    <Dialog open={dialogOpen} onOpenChange={setDialogOpen}>
      {trigger && <DialogTrigger asChild>{trigger}</DialogTrigger>}
      <DialogContent>
        <DialogHeader>
          <DialogTitle>
            {editingLabel ? m['common.labels.editLabel']() : m['common.mail.createNewLabel']()}
          </DialogTitle>
        </DialogHeader>
        <Form {...form}>
          <form
            onSubmit={form.handleSubmit(handleSubmit)}
            className="mt-4 space-y-4"
            onKeyDown={(e) => {
              if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
                e.preventDefault();
                form.handleSubmit(handleSubmit)();
              }
            }}
          >
            <div className="space-y-2">
              <FormField
                control={form.control}
                name="name"
                render={({ field }) => (
                  <FormItem>
                    <FormLabel>{m['common.labels.labelName']()}</FormLabel>
                    <FormControl>
                      <Input {...field} autoFocus />
                    </FormControl>
                    <FormMessage />
                  </FormItem>
                )}
              />
              <div className="space-y-2">
                <Label>{m['common.labels.color']()}</Label>
                <div className="w-full">
                  <div className="flex flex-wrap gap-2">
                    {LABEL_COLORS.map((color) => (
                      <button
                        key={color.backgroundColor}
                        type="button"
                        className={`size-8 rounded-full transition-transform ${
                          formColor?.backgroundColor.toString() === color.backgroundColor &&
                          formColor.textColor.toString() === color.textColor
                            ? 'ring-2 ring-foreground ring-offset-2 ring-offset-popover'
                            : 'hover:scale-110'
                        }`}
                        style={{ backgroundColor: labelDot(color) }}
                        onClick={() =>
                          form.setValue('color', {
                            backgroundColor: color.backgroundColor,
                            textColor: color.textColor,
                          })
                        }
                      />
                    ))}
                  </div>
                </div>
              </div>
            </div>
            <div className="flex justify-end gap-2">
              <Button type="button" variant="ghost" onClick={handleClose}>
                {m['common.actions.cancel']()}
              </Button>
              <Button type="submit">
                {editingLabel
                  ? m['common.actions.saveChanges']()
                  : m['common.labels.createLabel']()}
              </Button>
            </div>
          </form>
        </Form>
      </DialogContent>
    </Dialog>
  );
}
