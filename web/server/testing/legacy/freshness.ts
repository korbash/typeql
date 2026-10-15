import { createHash } from 'node:crypto';
import { existsSync, readFileSync, readdirSync, statSync, writeFileSync, unlinkSync } from 'node:fs';
import { resolve, relative } from 'node:path';
import { spawn } from 'node:child_process';
import { setTimeout as delay } from 'node:timers/promises';
import { settings } from './settings.ts';

function fingerprint(root: string, paths: string[], excludeTests = false): string {
  const files: string[] = [];
  const visit = (path: string) => {
    if (!existsSync(path)) return;
    if (statSync(path).isDirectory()) {
      for (const name of readdirSync(path).sort()) visit(resolve(path, name));
    } else if (!excludeTests || !path.endsWith('.test.ts')) files.push(path);
  };
  for (const path of paths) visit(resolve(root, path));
  const hash = createHash('sha256');
  const names = files.map(path => [relative(root, path).replaceAll('\\', '/'), path] as const);
  names.sort(([a], [b]) => a < b ? -1 : a > b ? 1 : 0);
  for (const [name, path] of names) hash.update(name).update('\0').update(readFileSync(path)).update('\0');
  return hash.digest('hex');
}

export const buildStampPath = (root: string) => resolve(root, 'web/dist/explorer/.typeql-build.json');
export const dependencyRevision = (root: string) => fingerprint(root, ['web/package.json', 'web/package-lock.json', 'web/vendor']);
export const frontendRevision = (root: string) => fingerprint(root, [
  'web/src', 'web/shared', 'web/public', 'web/angular.json', 'web/tsconfig.json',
  'web/tsconfig.app.json', 'web/package.json', 'web/package-lock.json', 'web/vendor',
]);

export function serviceRevision(root: string): string {
  const source = fingerprint(root, ['web/server', 'web/shared', 'web/dist/explorer/.typeql-build.json',
    process.env.TYPEQL_LSP_BIN || 'lsp/target/release/typeql-lsp'], true);
  const { databaseId, snowflake } = settings(root);
  return createHash('sha256').update(source).update(process.versions.node)
    .update(JSON.stringify({ databaseId, snowflake })).digest('hex');
}

export function run(command: string, args: string[], cwd: string): Promise<void> {
  return new Promise((accept, reject) => {
    // The launcher's stdout is reserved for the service address consumed by LSP.
    const child = spawn(command, args, { cwd, stdio: ['ignore', 2, 2] });
    child.once('error', reject);
    child.once('exit', code => code === 0 ? accept() : reject(new Error(`${command} завершился с кодом ${code}`)));
  });
}

export async function startupLock(root: string): Promise<() => void> {
  const path = resolve(root, '.typeql/explorer-start.lock');
  const owner = String(process.pid);
  const deadline = Date.now() + 120000;
  while (Date.now() < deadline) {
    try {
      writeFileSync(path, owner, { flag: 'wx', mode: 0o600 });
      return () => { if (readFileSync(path, 'utf8') === owner) unlinkSync(path); };
    } catch (error: any) { if (error.code !== 'EEXIST') throw error; }
    try {
      const previous = readFileSync(path, 'utf8'), pid = Number(previous);
      if (Number.isSafeInteger(pid) && pid > 1) {
        try { process.kill(pid, 0); }
        catch (error: any) {
          if (error.code === 'ESRCH' && readFileSync(path, 'utf8') === previous) unlinkSync(path);
        }
      }
    } catch { /* Another launcher released the lock. */ }
    await delay(50);
  }
  throw new Error('Другой LSP ещё обновляет веб-сервер. Повторите запуск.');
}

export async function ensureFrontend(root: string): Promise<void> {
  const directory = resolve(root, 'web');
  let stamp: { revision?: string; dependencies?: string } = {};
  try {
    const saved = JSON.parse(readFileSync(buildStampPath(root), 'utf8'));
    if (saved && typeof saved === 'object') stamp = saved;
  } catch { /* First build. */ }
  const index = resolve(directory, 'dist/explorer/browser/index.html');
  const assetsReady = () => {
    try {
      const html = readFileSync(index, 'utf8');
      return /<script\b[^>]*\bsrc="/.test(html) && [...html.matchAll(/<(?:script|link)\b[^>]*\b(?:src|href)="([^"]+)"/g)]
        .every(([, asset]) => /^(?:https?:|data:)/.test(asset) || existsSync(resolve(directory, 'dist/explorer/browser', asset.replace(/^\//, ''))));
    } catch { return false; }
  };
  if (stamp.revision === frontendRevision(root) && assetsReady()) return;
  const npm = process.platform === 'win32' ? 'npm.cmd' : 'npm';
  if (stamp.dependencies !== dependencyRevision(root) || !existsSync(resolve(directory, 'node_modules/@angular/cli/bin/ng.js'))) {
    await run(npm, ['ci', '--prefer-offline', '--no-audit', '--no-fund'], directory);
  }
  await run(npm, ['run', 'build'], directory);
  const built = JSON.parse(readFileSync(buildStampPath(root), 'utf8'));
  if (built.revision !== frontendRevision(root) || !assetsReady()) throw new Error('Веб-интерфейс изменился во время сборки. Повторите запуск LSP.');
}
