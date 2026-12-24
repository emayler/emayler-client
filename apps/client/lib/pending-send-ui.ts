import { toast } from 'sonner';
import { m } from '@/paraglide/messages';
import { humanizeOutboxError } from '@/lib/outbox-view';
import { formatDateTime } from '@/lib/utils';
import type { PendingSendUi } from '@/lib/pending-send';

/**
 * Sonner adapter for lib/pending-send: one non-blocking toast that counts
 * down ("Sending in 5s · Undo"), then reports what really happened.
 * `reopen` is offered when the message never reached the engine.
 */
export function createPendingSendUi(reopen?: () => void): PendingSendUi {
  const id = `pending-send-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
  return {
    countdown: ({ secondsLeft, onUndo }) => {
      toast(m['common.composer.sendingInSeconds']({ seconds: secondsLeft }), {
        id,
        duration: Number.POSITIVE_INFINITY,
        action: { label: m['common.toasts.undo'](), onClick: onUndo },
      });
    },
    working: () => {
      toast.loading(m['common.composer.sending'](), { id, action: undefined });
    },
    undoFailed: () => {
      toast.info(m['common.composer.undoTooLate'](), { id, action: undefined });
    },
    outcome: (outcome) => {
      if (outcome.kind === 'sent') {
        toast.success(m['pages.createEmail.emailSent'](), { id, action: undefined, duration: 4000 });
      } else if (outcome.kind === 'failed') {
        toast.error(
          `${m['pages.createEmail.emailQueued']()} — ${humanizeOutboxError(outcome.error, 'send', 'failed')}`,
          { id, action: undefined, duration: 10000 },
        );
      } else if (outcome.kind === 'uncertain') {
        toast.error(
          `${m['common.outbox.statusDeliveryUnconfirmed']()}${outcome.error ? ` — ${humanizeOutboxError(outcome.error, 'send', 'uncertain')}` : ''}`,
          { id, action: undefined, duration: 10000 },
        );
      } else {
        toast(m['pages.createEmail.emailQueued'](), { id, action: undefined, duration: 6000 });
      }
    },
    sendFailed: (error) => {
      console.error('Error sending email:', error);
      toast.error(m['pages.createEmail.failedToSendEmail'](), {
        id,
        duration: 10000,
        action: reopen ? { label: m['common.composer.reopen'](), onClick: reopen } : undefined,
      });
    },
    dismiss: () => {
      toast.dismiss(id);
    },
    scheduled: (at) => {
      toast.success(m['common.composer.scheduledToast']({ time: formatDateTime(at) }), {
        id,
        duration: 6000,
      });
    },
  };
}
