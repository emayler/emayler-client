import { paraglideVitePlugin } from '@inlang/paraglide-js';
import { reactRouter } from '@react-router/dev/vite';
import tsconfigPaths from 'vite-tsconfig-paths';
import oxlintPlugin from 'vite-plugin-oxlint';
import tailwindcss from '@tailwindcss/vite';
import babel from 'vite-plugin-babel';
import { defineConfig } from 'vite';
import { fileURLToPath } from 'node:url';
import { readdirSync, readFileSync } from 'node:fs';
import {
  buildLocaleChunkModule,
  transformParaglideMessageModule,
} from './lib/paraglide-locale-transform';

// Paraglide compiles all 21 locales into every message module (~860 KB
// minified in the main bundle). In the client build only, rewrite those
// modules to keep just the base locale plus a registry lookup, and emit one
// lazy chunk per other locale (virtual:emayl-locale/<locale>) that
// lib/paraglide-locale.ts preloads when the PARAGLIDE_LOCALE cookie selects
// it. The SSR/prerender build keeps the full modules. See
// lib/paraglide-locale-transform.ts; unexpected module shapes pass through
// untransformed.
const paraglideMessagesDir = fileURLToPath(new URL('./paraglide/messages', import.meta.url));
const paraglideRegistryPath = fileURLToPath(new URL('./paraglide/registry.js', import.meta.url));
let cachedParaglideModules: { fileName: string; source: string }[] | null = null;

function loadParaglideMessageModules() {
  if (cachedParaglideModules) return cachedParaglideModules;
  cachedParaglideModules = readdirSync(paraglideMessagesDir)
    .filter((name) => name.endsWith('.js') && name !== '_index.js')
    .sort()
    .map((fileName) => ({
      fileName,
      source: readFileSync(`${paraglideMessagesDir}/${fileName}`, 'utf8'),
    }));
  return cachedParaglideModules;
}

const paraglideLocaleSplitPlugin = {
  name: 'emayl-paraglide-locale-split',
  enforce: 'pre' as const,
  applyToEnvironment: (env: { name: string }) => env.name === 'client',
  resolveId(id: string) {
    if (id.startsWith('virtual:emayl-locale/')) return `\0${id}`;
  },
  load(id: string) {
    if (!id.startsWith('\0virtual:emayl-locale/')) return;
    const locale = id.slice('\0virtual:emayl-locale/'.length);
    return buildLocaleChunkModule(loadParaglideMessageModules(), locale, paraglideRegistryPath);
  },
  transform(code: string, id: string) {
    if (!id.includes('/paraglide/messages/') || !id.endsWith('.js') || id.endsWith('/_index.js')) {
      return;
    }
    const transformed = transformParaglideMessageModule(code);
    return transformed ?? undefined;
  },
  watchChange() {
    cachedParaglideModules = null;
  },
};

const ReactCompilerConfig = {
  /* ... */
};

// react-tweet (via streamdown) imports CSS modules that Node cannot load
// while React Router prerenders the SPA shell in the ssr environment;
// upstream relied on the Cloudflare runtime for this. Stub them only there;
// the client build keeps the real stylesheets.
const reactTweetCssStubForSsr = {
  name: 'react-tweet-css-stub-ssr',
  enforce: 'pre' as const,
  applyToEnvironment: (env: { name: string }) => env.name !== 'client',
  resolveId(source: string, importer?: string) {
    if (source === 'streamdown') {
      return fileURLToPath(new URL('./streamdown-ssr.stub.tsx', import.meta.url));
    }
    if (source === 'react-tweet') {
      return fileURLToPath(new URL('./react-tweet-ssr.stub.tsx', import.meta.url));
    }
    if (importer?.includes('react-tweet') && source.endsWith('.css')) {
      return fileURLToPath(new URL('./react-tweet-icons.stub.css', import.meta.url));
    }
    return null;
  },
};

export default defineConfig({
  plugins: [
    reactTweetCssStubForSsr,
    paraglideLocaleSplitPlugin,
    oxlintPlugin(),
    reactRouter(),
    babel({
      filter: /\.[jt]sx?$/,
      babelConfig: {
        presets: ['@babel/preset-typescript'], // if you use TypeScript
        plugins: [['babel-plugin-react-compiler', ReactCompilerConfig]],
      },
    }),
    tsconfigPaths(),
    tailwindcss(),
    paraglideVitePlugin({
      project: './project.inlang',
      outdir: './paraglide',
      strategy: ['cookie', 'baseLocale'],
    }),
  ],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    warmup: {
      clientFiles: ['./app/**/*', './components/**/*'],
    },
  },
  envPrefix: 'VITE_',
  esbuild: {
    pure: ['console.log'],
  },
  build: {
    sourcemap: false,
    // WKWebView in supported macOS releases is Safari 17+; targeting it lets
    // esbuild skip lowering newer syntax instead of paying for it per chunk.
    target: 'safari17',
    outDir: 'dist',
  },
  environments: {
    ssr: {
      resolve: {
        // Only the packages whose CSS-module imports break Node's SSR eval are
        // bundled into the server environment. Everything else (react et al.)
        // stays external so their CJS builds load via Node interop — a blanket
        // noExternal: true breaks the dev module runner ("module is not defined"
        // in react/jsx-dev-runtime).
        noExternal: ['streamdown', 'react-tweet'],
      },
    },
  },
  ssr: {
    noExternal: ['streamdown', 'react-tweet'],
  },
  resolve: {
    alias: [
      { find: 'tslib', replacement: 'tslib/tslib.es6.js' },
    ],
  },
});