import { describe, expect, it } from 'vitest';
import { deriveDraftStatus, type DraftStatusInput } from './draft-status';

const base: DraftStatusInput = {
  isSaving: false,
  saveFailed: false,
  lastSavedAt: null,
  hasUnsavedChanges: false,
  online: true,
};

describe('deriveDraftStatus', () => {
  it('is idle before anything was saved or while typing', () => {
    expect(deriveDraftStatus(base)).toBe('idle');
    expect(deriveDraftStatus({ ...base, lastSavedAt: 1, hasUnsavedChanges: true })).toBe('idle');
  });

  it('walks saving → saved on this Mac', () => {
    expect(deriveDraftStatus({ ...base, isSaving: true, hasUnsavedChanges: true })).toBe('saving');
    expect(deriveDraftStatus({ ...base, lastSavedAt: 5 })).toBe('savedLocal');
  });

  it('shows waiting for connection when saved while offline', () => {
    expect(deriveDraftStatus({ ...base, lastSavedAt: 5, online: false })).toBe('offline');
  });

  it('only reports synced when the engine confirmed the provider copy', () => {
    expect(deriveDraftStatus({ ...base, lastSavedAt: 5, serverCopyConfirmed: undefined })).toBe(
      'savedLocal',
    );
    expect(deriveDraftStatus({ ...base, lastSavedAt: 5, serverCopyConfirmed: false })).toBe(
      'savedLocal',
    );
    expect(deriveDraftStatus({ ...base, lastSavedAt: 5, serverCopyConfirmed: true })).toBe(
      'synced',
    );
  });

  it('reports a failed save over saved/offline until it succeeds, and saving wins over failed', () => {
    expect(
      deriveDraftStatus({ ...base, saveFailed: true, lastSavedAt: 5, online: false }),
    ).toBe('failed');
    expect(deriveDraftStatus({ ...base, saveFailed: true, isSaving: true })).toBe('saving');
    expect(deriveDraftStatus({ ...base, saveFailed: false, lastSavedAt: 6 })).toBe('savedLocal');
  });
});
