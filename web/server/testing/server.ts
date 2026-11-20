import {execFile} from 'node:child_process';
import {once} from 'node:events';
import {createServer} from 'node:net';
import {fileURLToPath} from 'node:url';
import {promisify} from 'node:util';

const run = promisify(execFile);
const extension = process.platform === 'win32' ? '.exe' : '';
const binary = process.env.TYPEQL_LSP_BIN || fileURLToPath(new URL(`../../../app/target/release/typeql-lsp${extension}`, import.meta.url));

async function freePort(): Promise<number> {
  const socket = createServer();
  socket.listen(0, '127.0.0.1');
  await once(socket, 'listening');
  const port = (socket.address() as {port: number}).port;
  await new Promise<void>((resolve, reject) => socket.close(error => error ? reject(error) : resolve()));
  return port;
}

export async function startServer(root: string, port?: number, extra: NodeJS.ProcessEnv = {}) {
  const env = {...process.env, ...extra, TYPEQL_SELECTED_LAUNCHER: 'test', TYPEQL_ROOT: root, PORT: String(port ?? await freePort())};
  const options = {cwd: root, env, timeout: 15000};
  const {stdout} = await run(binary, ['--web-start'], options);
  const launch = JSON.parse(stdout) as {origin: string; access_token: string};
  return {
    url: launch.origin,
    token: launch.access_token,
    async close() { await run(binary, ['owner', 'stop'], options); },
  };
}
