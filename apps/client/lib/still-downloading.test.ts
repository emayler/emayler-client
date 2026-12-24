import { expect, it } from 'vitest';
import { stillDownloading } from './still-downloading';

it('an empty folder counts as loading only while its own download runs', () => {
  expect(stillDownloading('inbox', ['INBOX', 'SENT'])).toBe(true);
  expect(stillDownloading('inbox', ['SENT'])).toBe(false);
  expect(stillDownloading('bin', ['*'])).toBe(true);
  expect(stillDownloading('snoozed', ['*'])).toBe(false);
  expect(stillDownloading('inbox', undefined)).toBe(false);
});
