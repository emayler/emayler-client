// tRPC link that transports calls as plain JSON over Tauri IPC.
// In Tauri it invokes the Rust `trpc_invoke` command; otherwise it falls
// back to a registered mock transport (see lib/mock-mail-server.ts in the
// client, registered via registerMockTransport).
import { observable } from '@trpc/server/observable';
import { TRPCClientError, type TRPCLink } from '@trpc/client';
import type { InferrableClientTypes } from '@trpc/server/unstable-core-do-not-import';

export type TrpcTransport = (path: string, input: unknown) => Promise<unknown>;

let mockTransport: TrpcTransport | null = null;

export function registerMockTransport(transport: TrpcTransport | null) {
  mockTransport = transport;
}

export function getMockTransport(): TrpcTransport | null {
  return mockTransport;
}

declare global {
  interface Window {
    __TAURI_INTERNALS__?: unknown;
    __TAURI__?: {
      core?: { invoke?: (cmd: string, args?: Record<string, unknown>) => Promise<unknown> };
      invoke?: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
    };
  }
}

export function isTauriRuntime(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

async function invokeTauri(path: string, input: unknown): Promise<unknown> {
  const tauri = (window as Window).__TAURI__;
  const invoke =
    tauri?.core?.invoke ??
    tauri?.invoke ??
    ((window as unknown as { __TAURI_INTERNALS__?: { invoke?: (cmd: string, args?: Record<string, unknown>) => Promise<unknown> } }).__TAURI_INTERNALS__?.invoke);
  if (!invoke) throw new Error('Tauri invoke is not available');
  return invoke('trpc_invoke', { path, input });
}

export function tauriLink<TRouter extends InferrableClientTypes>(): TRPCLink<TRouter> {
  return () => {
    return ({ op }) => {
      return observable((observer) => {
        let cancelled = false;
        (async () => {
          try {
            const result = isTauriRuntime()
              ? await invokeTauri(op.path, op.input)
              : mockTransport
                ? await mockTransport(op.path, op.input)
                : (() => {
                    throw new Error('No tRPC transport registered (not running under Tauri and no mock transport set up)');
                  })();
            if (!cancelled) {
              observer.next({ result: { type: 'data', data: result } });
              observer.complete();
            }
          } catch (err) {
            if (!cancelled) {
              // Engine errors arrive as plain {code, message} objects over
              // Tauri IPC; preserve the message (and code) instead of
              // collapsing to "[object Object]".
              const shaped =
                err instanceof Error
                  ? err
                  : err && typeof err === 'object' && 'message' in err
                    ? Object.assign(new Error(String((err as { message: unknown }).message)), err)
                    : new Error(String(err));
              observer.error(TRPCClientError.from(shaped));
            }
          }
        })();
        return () => {
          cancelled = true;
        };
      });
    };
  };
}