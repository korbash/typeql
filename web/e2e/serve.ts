import {mkdtemp, mkdir, rm, writeFile} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {startServer} from '../server/testing/server.ts';

const sdk = fileURLToPath(new URL('../../', import.meta.url));
const root = process.env.TYPEQL_TEST_PROJECT || sdk;
const port = Number(process.env.TYPEQL_E2E_PORT || '4311');
const directory = await mkdtemp(join(tmpdir(), 'typeql-browser-test-'));
const marker = join(root, `.typeql/browser-test-${port}.json`);
let app: Awaited<ReturnType<typeof startServer>> | undefined;
try {
  await mkdir(join(root, '.typeql'), {recursive: true});
  app = await startServer(root, port, {
    PATH: process.env.TYPEQL_NO_NODE_PATH || process.env.PATH,
    TYPEQL_LIBRARY_ROOT: sdk,
    TYPEQL_PREVIEW_DIR: directory,
  });
  await writeFile(marker, JSON.stringify({directory, token: app.token}), {mode: 0o600});
  await new Promise<void>(resolve => {
    const keepAlive = setInterval(() => {}, 60000);
    const stop = () => { clearInterval(keepAlive); resolve(); };
    process.once('SIGTERM', stop);
    process.once('SIGINT', stop);
  });
} finally {
  try { await app?.close(); }
  finally {
    await rm(marker, {force: true});
    await rm(directory, {recursive: true, force: true});
  }
}
