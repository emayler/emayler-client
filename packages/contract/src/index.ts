export * from './shared/index';
// AppRouter is TYPE-ONLY from the browser's perspective: a runtime re-export
// would evaluate @trpc/server in a non-server environment, which tRPC guards
// against. 'export type' is erased at emit, so the webview never loads the
// server builder; only Node-side tooling (tests, future CLI) imports './router'.
export type { AppRouter } from './router';
export * from './link';
