import { useMediaQuery } from './use-media-query';
import { isNativeMacOS, trafficLightsNeedInset } from '@/lib/native-traffic-light';

/**
 * True when the window's first visible header sits below the macOS
 * traffic lights: packaged Tauri macOS shell at a width where the
 * sidebar (and its own 52px title strip) is not reserving that space.
 * Never true in a browser.
 */
export function useTrafficLightInset(query = '(max-width: 767px)'): boolean {
  const belowBreakpoint = useMediaQuery(query);
  return trafficLightsNeedInset(isNativeMacOS(), belowBreakpoint);
}
