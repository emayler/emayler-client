import { describe, expect, it } from 'vitest';
import { folderFromMailPathname } from './mail-route';

describe('folderFromMailPathname', () => {
  it('reads the folder synchronously from the route pathname', () => {
    expect(folderFromMailPathname('/mail/sent')).toBe('sent');
    expect(folderFromMailPathname('/mail/archive/')).toBe('archive');
    expect(folderFromMailPathname('/mail/label%2Fwork')).toBe('label/work');
  });

  it('ignores non-folder routes and other sections', () => {
    expect(folderFromMailPathname('/mail')).toBeUndefined();
    expect(folderFromMailPathname('/mail/compose')).toBeUndefined();
    expect(folderFromMailPathname('/mail/unified')).toBeUndefined();
    expect(folderFromMailPathname('/settings/general')).toBeUndefined();
    expect(folderFromMailPathname(undefined)).toBeUndefined();
  });
});
