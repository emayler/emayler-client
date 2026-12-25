import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogTitle } from '@/components/ui/dialog';
import { Button } from '@/components/ui/button';
import { m } from '@/paraglide/messages';

export function ConfirmDelete({ title, body, action, onClose, onConfirm }: { title: string; body: string; action?: string; onClose: () => void; onConfirm: () => void }) {
  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="max-w-[400px]">
        <DialogTitle>{title}</DialogTitle>
        <DialogDescription className="mt-2">{body}</DialogDescription>
        <DialogFooter className="mt-6">
          <Button variant="secondary" onClick={onClose}>{m['common.actions.cancel']()}</Button>
          <Button variant="destructive" onClick={() => { onClose(); onConfirm(); }}>{action ?? m['common.actions.confirmDelete']()}</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
