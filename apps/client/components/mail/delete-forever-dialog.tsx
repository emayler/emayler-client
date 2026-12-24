import { deleteConfirmAtom, useSettleDeleteConfirm } from '@/lib/permanent-delete';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogTitle,
} from '@/components/ui/dialog';
import { Button } from '@/components/ui/button';
import { m } from '@/paraglide/messages';
import { useAtomValue } from 'jotai';

export function DeleteForeverDialog() {
  const pending = useAtomValue(deleteConfirmAtom);
  const settle = useSettleDeleteConfirm();
  return (
    <Dialog open={!!pending} onOpenChange={(open) => !open && settle(false)}>
      <DialogContent className="max-w-sm">
        <DialogTitle>{m['common.app.deleteForeverTitle']()}</DialogTitle>
        <DialogDescription className="mt-2">
          {m['common.app.deleteForeverBody']({ count: pending?.count ?? 1 })}
        </DialogDescription>
        <DialogFooter className="mt-6 flex-row justify-end">
          <Button variant="ghost" onClick={() => settle(false)}>
            {m['common.actions.cancel']()}
          </Button>
          <Button variant="destructive" onClick={() => settle(true)}>
            {m['common.app.deleteForever']()}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
