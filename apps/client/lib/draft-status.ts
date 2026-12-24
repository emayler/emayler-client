/**
 * Composer footer draft status. Derived only from what the draft-save code
 * actually knows, so it never claims more than is true:
 *
 *   saving → saved on this Mac → (synced, only when the engine confirms the
 *   provider copy) · waiting for connection (offline) · couldn't save (retry)
 *
 * `serverCopyConfirmed` must stay undefined until the engine reports the
 * provider copy; the composer currently has no such signal, so "Synced" is
 * never shown speculatively.
 */
export type DraftStatus =
  | 'idle'
  | 'saving'
  | 'savedLocal'
  | 'synced'
  | 'offline'
  | 'failed';

export interface DraftStatusInput {
  isSaving: boolean;
  saveFailed: boolean;
  lastSavedAt: number | null;
  hasUnsavedChanges: boolean;
  online: boolean;
  serverCopyConfirmed?: boolean;
}

export function deriveDraftStatus(input: DraftStatusInput): DraftStatus {
  if (input.isSaving) return 'saving';
  if (input.saveFailed) return 'failed';
  if (input.lastSavedAt == null || input.hasUnsavedChanges) return 'idle';
  if (input.serverCopyConfirmed === true) return 'synced';
  if (!input.online) return 'offline';
  return 'savedLocal';
}
