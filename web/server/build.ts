import { mkdirSync, writeFileSync, renameSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { buildStampPath, dependencyRevision, frontendRevision, run } from './build-support.ts';
import './generate-contract.ts';

const root = fileURLToPath(new URL('../../', import.meta.url));
const revision = frontendRevision(root);
await run(process.execPath, [resolve(root, 'web/node_modules/@angular/cli/bin/ng.js'), 'build', ...process.argv.slice(2)], resolve(root, 'web'));
if (revision !== frontendRevision(root)) throw new Error('Исходники веба изменились во время сборки. Повторите сборку.');
const path = buildStampPath(root);
mkdirSync(dirname(path), { recursive: true });
const temporary = path + '.' + process.pid + '.tmp';
writeFileSync(temporary, JSON.stringify({ revision, dependencies: dependencyRevision(root) }));
renameSync(temporary, path);
