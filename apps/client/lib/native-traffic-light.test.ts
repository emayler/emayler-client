import { isMacPlatform, trafficLightsNeedInset } from './native-traffic-light';
import { describe, expect, it } from 'vitest';

describe('isMacPlatform', () => {
  it('recognises macOS platform strings', () => {
    expect(isMacPlatform('MacIntel')).toBe(true);
    expect(isMacPlatform('MacARM64')).toBe(true);
  });

  it('rejects other platforms', () => {
    expect(isMacPlatform('Win32')).toBe(false);
    expect(isMacPlatform('Linux x86_64')).toBe(false);
    expect(isMacPlatform('')).toBe(false);
  });
});

describe('trafficLightsNeedInset', () => {
  it('applies only in the native macOS shell below the sidebar breakpoint', () => {
    expect(trafficLightsNeedInset(true, true)).toBe(true);
    expect(trafficLightsNeedInset(true, false)).toBe(false);
    expect(trafficLightsNeedInset(false, true)).toBe(false);
    expect(trafficLightsNeedInset(false, false)).toBe(false);
  });
});
