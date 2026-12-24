import { resolveAnimationsEnabled } from '@/lib/motion-preference';
import { useMediaQuery } from './use-media-query';
import { useSettings } from './use-settings';

export function useAnimations() {
  const { data } = useSettings();

  // Fallback matches the contract default (on); ClientProviders mirrors
  // the persisted setting onto <html data-animations> (and localStorage)
  // as the CSS authority.
  const reducedMotion = useMediaQuery('(prefers-reduced-motion: reduce)');
  return resolveAnimationsEnabled({
    configured: data?.settings?.animations,
    reducedMotion,
  });
}
