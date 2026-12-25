#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
node --input-type=module <<'JS'
import { readFileSync } from 'node:fs';
const read = path => readFileSync(path, 'utf8');
const version = JSON.parse(read('apps/client/src-tauri/tauri.conf.json')).version;
if (!/^\d+\.\d+\.\d+(-[\w.-]+)?$/.test(version)) throw Error('Invalid app version');
for (const path of ['package.json', 'apps/client/package.json']) {
  if (JSON.parse(read(path)).version !== version) throw Error('Version mismatch in ' + path);
}
const cargo = read('apps/client/src-tauri/Cargo.toml').split('\n[lib]')[0];
if (cargo.match(/^version\s*=\s*"([^"]+)"/m)?.[1] !== version) throw Error('Tauri crate version mismatch');
if (!read('CHANGELOG.md').split('\n').some(line => line === '## ' + version || line.startsWith('## ' + version + ' '))) {
  throw Error('Missing changelog entry for ' + version);
}
console.log('Checked OpenMayl ' + version);
JS
pnpm --filter @emayl/client test
cargo test --workspace --locked
