import { expect, it } from 'vitest';
import { fmtSpan } from '@/components/calendar/dates';

it('says how long an event takes', () => {
  expect([45, 60, 105, 1440, 1500].map(fmtSpan)).toEqual(['45 minutes', '1 hour', '1 hour 45 minutes', '1 day', '1 day 1 hour']);
});
