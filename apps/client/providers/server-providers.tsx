import { QueryProvider } from './query-provider';
import type { PropsWithChildren } from 'react';

// Client-only providers for the local (Tauri) app. The hosted Autumn
// billing provider was removed entirely: the local client has no billing.
export function ServerProviders({
  children,
  connectionId,
}: PropsWithChildren<{ connectionId: string | null }>) {
  return <QueryProvider connectionId={connectionId}>{children}</QueryProvider>;
}
