import { createHash } from 'node:crypto';
import { existsSync, readFileSync, readdirSync, statSync } from 'node:fs';
import { resolve, relative } from 'node:path';
import { spawn } from 'node:child_process';

function fingerprint(root: string, paths: string[]): string {
  const files: string[] = [];
  const visit = (path: string) => {
    if (!existsSync(path)) return;
    if (statSync(path).isDirectory()) {
      for (const name of readdirSync(path).sort()) visit(resolve(path, name));
    } else files.push(path);
  };
  for (const path of paths) visit(resolve(root, path));
  const hash = createHash('sha256');
  const names = files.map(path => [relative(root, path).replaceAll('\\', '/'), path] as const);
  names.sort(([a], [b]) => Buffer.compare(Buffer.from(a), Buffer.from(b)));
  for (const [name, path] of names) hash.update(name).update('\0').update(readFileSync(path)).update('\0');
  return hash.digest('hex');
}

export const buildStampPath = (root: string) => resolve(root, 'web/dist/explorer/.typeql-build.json');
const inputs: {dependencies: string[]; sources: string[]} = JSON.parse(
  readFileSync(new URL('../../tools/frontend-assets/inputs.json', import.meta.url), 'utf8'),
);
export const dependencyRevision = (root: string) => fingerprint(root, inputs.dependencies);
export const frontendRevision = (root: string) => fingerprint(root, [...inputs.sources, ...inputs.dependencies]);

export function run(command: string, args: string[], cwd: string): Promise<void> {
  return new Promise((accept, reject) => {
    // The launcher's stdout is reserved for the service address consumed by LSP.
    const child = spawn(command, args, { cwd, stdio: ['ignore', 2, 2] });
    child.once('error', reject);
    child.once('exit', code => code === 0 ? accept() : reject(new Error(`${command} завершился с кодом ${code}`)));
  });
}
