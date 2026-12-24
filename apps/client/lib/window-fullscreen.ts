// Zoom produces a burst of resize events. Only native fullscreen changes
// the traffic-light clearance, so check once after the window settles.
export function watchFullscreen(
  target: Pick<Window, 'addEventListener' | 'removeEventListener'>,
  read: () => Promise<boolean>,
  update: (fullscreen: boolean) => void,
) {
  let timer: ReturnType<typeof setTimeout> | undefined;
  let revision = 0;
  const sync = async () => {
    const requested = revision;
    try {
      const fullscreen = await read();
      if (requested === revision) update(fullscreen);
    } catch {
      // Keep the last known clearance while the native window is unavailable.
    }
  };
  const resize = () => {
    revision++;
    clearTimeout(timer);
    timer = setTimeout(sync, 100);
  };
  target.addEventListener('resize', resize);
  void sync();
  return () => {
    revision++;
    clearTimeout(timer);
    target.removeEventListener('resize', resize);
  };
}
