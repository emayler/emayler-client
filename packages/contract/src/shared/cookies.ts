// Copied from the upstream project (apps/server; MIT — copyright notice preserved in LICENSE)
// CookiePreferences types only; server-only cookie-category metadata (TrackingCategory) omitted.

export type CookieCategory = 'necessary' | 'functional' | 'analytics' | 'marketing';

export interface CookiePreferences {
  necessary: boolean;
  analytics: boolean;
  marketing: boolean;
  preferences: boolean;
}

export const COOKIE_CONSENT_KEY = 'cookieConsent';
export const COOKIE_PREFERENCES_KEY = 'cookiePreferences';
