import { invoke, isTauri } from '@tauri-apps/api/core';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { useEffect } from 'react';

export function useWindowZoom() {
  useEffect(() => {
    if (!isTauri() || !navigator.platform.startsWith('Mac') || getCurrentWindow().label !== 'main')
      return;

    let running = false;
    let down: MouseEvent | undefined;
    const step = (progress: number) => invoke<void>('zoom_step', { progress });
    async function zoom() {
      if (running) return;
      running = true;
      try {
        await step(0);
        const start = performance.now();
        // One outstanding frame at a time lets WebKit repaint between AppKit size changes.
        while (true) {
          const now = await new Promise<number>((resolve) => requestAnimationFrame(resolve));
          const t = Math.min(1, Math.max(0, (now - start) / 245));
          if (t === 1) break;
          if (t > 0) await step(t * t * (3 - 2 * t));
        }
        await step(1);
      } catch (error) {
        console.error('Window zoom failed', error);
      } finally {
        running = false;
      }
    }
    const press = (event: MouseEvent) => {
      down = event.detail === 2 && event.button === 0 && event.target instanceof Element &&
        event.target.hasAttribute('data-tauri-drag-region') ? event : undefined;
    };
    const release = (event: MouseEvent) => {
      const first = down;
      down = undefined;
      if (!first || first.target !== event.target || event.button !== 0 ||
          event.clientX !== first.clientX || event.clientY !== first.clientY ||
          document.documentElement.dataset.animations === 'false') return;
      // Tauri otherwise starts a second, synchronous zoom on mouseup.
      event.stopPropagation();
      void zoom();
    };
    window.addEventListener('mousedown', press, true);
    window.addEventListener('mouseup', release, true);
    return () => {
      window.removeEventListener('mousedown', press, true);
      window.removeEventListener('mouseup', release, true);
    };
  }, []);
}
