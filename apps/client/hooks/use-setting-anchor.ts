import { useEffect } from 'react';
import { useLocation } from 'react-router';
import { SETTING_IDS, SETTING_FALLBACK } from '@/config/settings-search';
import { anchorSelector } from '@/lib/settings-search';

const FOCUSABLE =
  'input:not([disabled]),select:not([disabled]),textarea:not([disabled]),button:not([disabled]),[role="switch"],[role="combobox"],[role="radio"],a[href]';
/** Same focus ring as the settings controls, held briefly on the row. */
const HIGHLIGHT = ['ring-2', 'ring-inset', 'ring-mainBlue/60'];

function reveal(row: HTMLElement) {
  row.scrollIntoView({ block: 'center' });
  const target = row.matches(FOCUSABLE) ? row : row.querySelector<HTMLElement>(FOCUSABLE);
  target?.focus({ preventScroll: true });
  row.classList.add(...HIGHLIGHT);
  window.setTimeout(() => row.classList.remove(...HIGHLIGHT), 2000);
}

/**
 * After choosing a settings search result (`/settings/page#id`), scrolls to the
 * matching row, focuses its control and highlights it. The page may still be
 * loading its data, so the row is looked up for a few seconds.
 */
export function useSettingAnchor() {
  const { hash, key, pathname } = useLocation();
  useEffect(() => {
    const id = decodeURIComponent(hash.slice(1));
    if (!id || !SETTING_IDS.includes(id)) return;
    const started = Date.now();
    let timer: number | undefined;
    const attempt = () => {
      const row =
        document.querySelector<HTMLElement>(anchorSelector(id)) ??
        (Date.now() - started > 3500 && SETTING_FALLBACK[id]
          ? document.querySelector<HTMLElement>(anchorSelector(SETTING_FALLBACK[id]))
          : null);
      if (row) return reveal(row);
      if (Date.now() - started < 4000) timer = window.setTimeout(attempt, 100);
    };
    attempt();
    return () => window.clearTimeout(timer);
  }, [hash, key, pathname]);
}
