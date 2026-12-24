const BASE_MS = 3000;
const MAX_MS = 5 * 60 * 1000;

/** Delay before the next autosave attempt: 3s normally, doubling per consecutive failure, capped. */
export function autosaveDelay(consecutiveFailures: number): number {
  const n = Math.max(0, Math.min(Math.floor(consecutiveFailures), 16));
  return Math.min(BASE_MS * 2 ** n, MAX_MS);
}
