import { preloadActiveLocaleMessages } from '@/lib/paraglide-locale';
import { startTransition, StrictMode } from 'react';
import { HydratedRouter } from 'react-router/dom';
import { hydrateRoot } from 'react-dom/client';

// Load the active locale's message chunk (when the PARAGLIDE_LOCALE cookie
// selects a non-base locale) before first render so synchronous paraglide
// calls resolve in that locale. The base locale needs no chunk, so the
// common path starts immediately; failures fall back to English strings.
void preloadActiveLocaleMessages().then(() => {
  startTransition(() => {
    hydrateRoot(
      document,
      <StrictMode>
        {/* Commit route/navigation state synchronously: folder switches must
            never paint the previous folder's rows under the new URL (M-03). */}
        <HydratedRouter useTransitions={false} />
      </StrictMode>,
    );
  });
});
