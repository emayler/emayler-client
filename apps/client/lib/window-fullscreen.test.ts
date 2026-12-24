import { afterEach, expect, it, vi } from 'vitest';
import { watchFullscreen } from './window-fullscreen';

afterEach(() => { vi.useRealTimers(); });

it('does no native polling during zoom and checks once when settled', async () => {
  vi.useFakeTimers();
  const target = new EventTarget();
  const read = vi.fn().mockResolvedValueOnce(false).mockResolvedValue(true);
  const update = vi.fn();
  const stop = watchFullscreen(target, read, update);
  await vi.advanceTimersByTimeAsync(0);
  expect(update).toHaveBeenCalledWith(false);
  for (let frame = 0; frame < 30; frame++) {
    target.dispatchEvent(new Event('resize'));
    await vi.advanceTimersByTimeAsync(16);
  }
  expect(read).toHaveBeenCalledTimes(1);
  await vi.advanceTimersByTimeAsync(100);
  expect(read).toHaveBeenCalledTimes(2);
  expect(update).toHaveBeenLastCalledWith(true);
  stop();
});

it('ignores late answers and cancels queued calls when the sidebar unmounts', async () => {
  vi.useFakeTimers();
  const target = new EventTarget();
  const read = vi.fn().mockResolvedValue(false);
  const update = vi.fn();
  const stop = watchFullscreen(target, read, update);
  target.dispatchEvent(new Event('resize'));
  await vi.advanceTimersByTimeAsync(10);
  expect(update).not.toHaveBeenCalled();
  stop();
  target.dispatchEvent(new Event('resize'));
  await vi.advanceTimersByTimeAsync(200);
  expect(read).toHaveBeenCalledTimes(1);
  expect(update).not.toHaveBeenCalled();
});
