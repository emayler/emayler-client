import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

/** Compile the paraglide message catalogs before unit tests import them. */
export default function setup() {
  const root = fileURLToPath(new URL('.', import.meta.url));
  execFileSync(
    process.execPath,
    [
      'node_modules/@inlang/paraglide-js/bin/run.js',
      'compile',
      '--project',
      './project.inlang',
      '--outdir',
      './paraglide',
      '--strategy',
      'cookie',
      'baseLocale',
    ],
    { cwd: root, stdio: 'ignore' },
  );
}
