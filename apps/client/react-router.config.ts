import type { Config } from '@react-router/dev/config';

export default {
  ssr: false,
  buildDirectory: 'dist',
  appDirectory: 'app',
  routeDiscovery: {
    mode: 'initial',
  },
  // No PWA prerender: OpenMayl is a Tauri app, not a deployed SPA. Prerendering the
  // manifest drags the server-build module into the dev server (jsx-dev-runtime
  // CJS/ESM interop failure). The SPA fallback covers all routes.
  future: {
    v8_viteEnvironmentApi: true,
  },
} satisfies Config;