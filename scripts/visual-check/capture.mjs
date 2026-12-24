#!/usr/bin/env node
// Headless screenshot driver for scripts/ui-visual-check.sh.
// Dependency-free (Node builtins + raw CDP over WebSocket) because the repo
// has no Playwright/Puppeteer and no cached browser downloads.
// Contract: capture the fixed viewport x theme x screen matrix, write PNGs
// + manifest.json, print one PASS/FAIL line per shot (FAIL = missing or
// <10KB). Always kills the Chrome it launched, even on SIGINT/SIGTERM.
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import { mkdir, stat, writeFile } from 'node:fs/promises';
import path from 'node:path';

// --- args ---------------------------------------------------------------
function argOf(name, fallback) {
  const i = process.argv.indexOf(name);
  return i >= 0 && process.argv[i + 1] ? process.argv[i + 1] : fallback;
}
const BASE = argOf('--base', 'http://127.0.0.1:1431').replace(/\/$/, '');
const OUT = argOf('--out', '');
const CDP_PORT = Number(argOf('--cdp-port', '19431'));
const PROFILE = argOf('--profile', '');
if (!OUT || !PROFILE) {
  console.error('capture.mjs: --out and --profile are required');
  process.exit(2);
}

// --- fixed matrix (keep in sync with the shell script header) -----------
const VIEWPORTS = [
  { width: 1440, height: 900, label: '1440x900', mobile: false },
  { width: 390, height: 844, label: '390x844', mobile: true },
];
const THEMES = ['dark', 'light'];
const SCREENS = [
  {
    id: 'inbox',
    path: '/mail/inbox?threadId=thread-design-review',
    marker: 'Design review: onboarding flow',
  },
  { id: 'calendar', path: '/calendar', marker: new Date().toLocaleString('en', { month: 'long' }) },
  { id: 'settings-appearance', path: '/settings/appearance', marker: 'Appearance' },
  { id: 'login', path: '/login', marker: 'Add your email' },
];
const SCALE = Number(process.env.EMAYL_VISUAL_SCALE ?? 1);
const MIN_BYTES = 10 * 1024;
const LOAD_TIMEOUT_MS = 30_000;
const MARKER_TIMEOUT_MS = 20_000;
const SETTLE_MS = 700;

// --- chrome discovery -----------------------------------------------------
const CHROME_CANDIDATES = [
  process.env.CHROME_BIN,
  '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
  '/usr/bin/google-chrome',
  '/usr/bin/chromium',
  '/usr/bin/chromium-browser',
].filter(Boolean);
const CHROME = CHROME_CANDIDATES.find((c) => existsSync(c));
if (!CHROME) {
  console.error('capture.mjs: no Chrome/Chromium found (set CHROME_BIN)');
  process.exit(2);
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// --- minimal CDP client ---------------------------------------------------
class Cdp {
  constructor(ws) {
    this.ws = ws;
    this.nextId = 1;
    this.pending = new Map();
    this.listeners = new Map(); // method -> Set<fn>
    ws.addEventListener('message', (ev) => {
      let msg;
      try { msg = JSON.parse(ev.data); } catch { return; }
      if (msg.id && this.pending.has(msg.id)) {
        const { resolve, reject } = this.pending.get(msg.id);
        this.pending.delete(msg.id);
        if (msg.error) reject(new Error(msg.method ?? 'CDP error') + ': ' + JSON.stringify(msg.error));
        else resolve(msg.result ?? {});
        return;
      }
      const fns = this.listeners.get(msg.method);
      if (fns) for (const fn of [...fns]) fn(msg.params ?? {});
    });
  }
  send(method, params = {}, sessionId) {
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this.ws.send(JSON.stringify({ id, method, params, ...(sessionId ? { sessionId } : {}) }));
    });
  }
  once(method) {
    return new Promise((resolve) => {
      const fn = (params) => {
        this.listeners.get(method)?.delete(fn);
        resolve(params);
      };
      if (!this.listeners.has(method)) this.listeners.set(method, new Set());
      this.listeners.get(method).add(fn);
    });
  }
  on(method, fn) {
    if (!this.listeners.has(method)) this.listeners.set(method, new Set());
    this.listeners.get(method).add(fn);
  }
  close() { try { this.ws.close(); } catch { /* already closed */ } }
}

async function waitForDevTools(port, timeoutMs) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      const res = await fetch(`http://127.0.0.1:${port}/json/version`);
      if (res.ok) return (await res.json()).webSocketDebuggerUrl;
    } catch { /* not up yet */ }
    await sleep(250);
  }
  throw new Error(`Chrome DevTools endpoint did not come up on port ${port}`);
}

// --- main -----------------------------------------------------------------
let chromeProc = null;
async function killChrome() {
  if (!chromeProc) return;
  const proc = chromeProc;
  chromeProc = null;
  try { proc.kill('SIGTERM'); } catch { /* gone */ }
  await sleep(300);
  try { if (proc.exitCode === null) proc.kill('SIGKILL'); } catch { /* gone */ }
}

const shots = [];
const manifest = {
  generatedAt: new Date().toISOString(),
  source: 'working tree',
  base: BASE,
  shots,
};

async function main() {
  await mkdir(OUT, { recursive: true });
  await mkdir(PROFILE, { recursive: true });

  chromeProc = spawn(CHROME, [
    '--headless=new',
    '--disable-gpu',
    `--force-device-scale-factor=${SCALE}`, // sandboxed frames ignore the emulated scale
    '--no-first-run',
    '--no-default-browser-check',
    '--hide-scrollbars',
    '--mute-audio',
    `--user-data-dir=${PROFILE}`,
    `--remote-debugging-port=${CDP_PORT}`,
    '--remote-debugging-address=127.0.0.1',
    'about:blank',
  ], { stdio: 'ignore' });

  const wsUrl = await waitForDevTools(CDP_PORT, 30_000);
  const ws = new WebSocket(wsUrl);
  await new Promise((resolve, reject) => {
    ws.addEventListener('open', resolve, { once: true });
    ws.addEventListener('error', reject, { once: true });
  });
  const cdp = new Cdp(ws);

  const { targetId } = await cdp.send('Target.createTarget', { url: 'about:blank' });
  const { sessionId } = await cdp.send('Target.attachToTarget', { targetId, flatten: true });
  const send = (method, params) => cdp.send(method, params, sessionId);

  await send('Page.enable');
  await send('Runtime.enable');
  await send('Emulation.setDeviceMetricsOverride', {
    width: VIEWPORTS[0].width, height: VIEWPORTS[0].height,
    deviceScaleFactor: 1, mobile: false,
  });

  const evaluate = async (expression) => {
    const res = await send('Runtime.evaluate', { expression, returnByValue: true });
    if (res.exceptionDetails) {
      throw new Error('evaluate failed: ' + JSON.stringify(res.exceptionDetails.exception ?? res.exceptionDetails));
    }
    return res.result?.value;
  };

  const navigate = async (url) => {
    const loaded = cdp.once('Page.loadEventFired');
    await send('Page.navigate', { url });
    await Promise.race([
      loaded,
      sleep(LOAD_TIMEOUT_MS).then(() => { throw new Error(`load timeout: ${url}`); }),
    ]);
  };

  const waitForMarker = async (marker) => {
    const deadline = Date.now() + MARKER_TIMEOUT_MS;
    while (Date.now() < deadline) {
      try {
        if (await evaluate(`document.body?.innerText?.includes(${JSON.stringify(marker)}) ?? false`)) return true;
      } catch { /* page still navigating */ }
      await sleep(400);
    }
    return false;
  };

  // Seed the app's own local profile (lib/local-session.ts) so the guarded
  // routes (/mail/*, /settings/*) render instead of redirecting to /login.
  // Mock mail needs no activation: providers/query-provider.tsx registers
  // the mock transport unconditionally, and the plain-browser fallback
  // (html.browser-fallback) is added automatically outside Tauri.
  await navigate(BASE + '/');
  await evaluate(`localStorage.setItem('emayl.profile', JSON.stringify({
    name: 'Visual Check', email: 'visual-check@emayl.local' }))`);
  // Returning-user state (lib/first-run.ts): without this the first-run
  // onboarding carousel overlays every authenticated screen.
  await evaluate(`localStorage.setItem('hasCompletedOnboarding', 'true')`);

  let failures = 0;
  for (const theme of THEMES) {
    // next-themes: storageKey 'theme' + prefers-color-scheme emulation.
    // The mock settings store colorTheme 'system', so the emulated scheme
    // is what resolves light/dark.
    await evaluate(`localStorage.setItem('theme', ${JSON.stringify(theme)})`);
    await send('Emulation.setEmulatedMedia', {
      features: [{ name: 'prefers-color-scheme', value: theme }],
    });
    for (const viewport of VIEWPORTS) {
      await send('Emulation.setDeviceMetricsOverride', {
        width: viewport.width, height: viewport.height,
        deviceScaleFactor: SCALE, mobile: viewport.mobile,
      });
      for (const screen of SCREENS) {
        const file = `${screen.id}_${viewport.label}_${theme}.png`;
        const outPath = path.join(OUT, file);
        let status = 'FAIL';
        let bytes = 0;
        let markerSeen = false;
        let finalUrl = '';
        try {
          await navigate(BASE + screen.path);
          markerSeen = await waitForMarker(screen.marker);
          await sleep(SETTLE_MS);
          finalUrl = (await evaluate('location.href')) ?? '';
          const shot = await send('Page.captureScreenshot', { format: 'png', fromSurface: true });
          await writeFile(outPath, Buffer.from(shot.data, 'base64'));
          bytes = (await stat(outPath)).size;
          status = markerSeen && finalUrl === BASE + screen.path && bytes >= MIN_BYTES ? 'PASS' : 'FAIL';
        } catch (err) {
          console.error(`  capture error (${file}): ${err.message}`);
        }
        if (status === 'FAIL') failures++;
        shots.push({
          file,
          path: outPath,
          screen: screen.id,
          viewport: viewport.label,
          theme,
          url: BASE + screen.path,
          finalUrl,
          markerSeen,
          bytes,
          status,
          timestamp: new Date().toISOString(),
        });
        console.log(`${status} ${screen.id} ${viewport.label} ${theme} ${file} (${bytes} bytes)`);
      }
    }
  }

  cdp.close();
  return failures;
}

let exitCode = 1;
try {
  const failures = await main();
  exitCode = failures > 0 ? 1 : 0;
} catch (err) {
  console.error('capture.mjs: ' + (err.stack ?? err.message ?? err));
  exitCode = 1;
} finally {
  try {
    await writeFile(path.join(OUT, 'manifest.json'), JSON.stringify(manifest, null, 2) + '\n');
  } catch { /* out dir may not exist if we failed very early */ }
  await killChrome();
}
process.exit(exitCode);
