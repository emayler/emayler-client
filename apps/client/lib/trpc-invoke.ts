import { getMockTransport } from '@emayl/contract';
import { invoke as tauriInvoke, isTauri } from '@tauri-apps/api/core';

/**
 * `invoke` for `trpc_invoke` calls made outside the tRPC client (settings cards). In the packaged
 * app it is Tauri's invoke; in a plain browser (dev server, headless visual checks) the same
 * procedure goes to the mock mail transport, so those screens render real data there too.
 */
export async function invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  if (!isTauri() && command === 'trpc_invoke') {
    const transport = getMockTransport();
    if (!transport) throw new Error('Mock transport not registered');
    return (await transport(String(args?.path), args?.input)) as T;
  }
  return tauriInvoke<T>(command, args);
}
