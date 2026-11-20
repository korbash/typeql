import {randomBytes} from 'node:crypto';
// HTTP integration tests use the production Rust server with a fixture SQL backend.
import { spawn,spawnSync } from 'node:child_process';
import { createServer } from 'node:net';
import { once } from 'node:events';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';

export async function startServer(root: string) {
  const socket = createServer();
  socket.listen(0, '127.0.0.1');
  await once(socket, 'listening');
  const port = (socket.address() as { port: number }).port;
  await new Promise<void>((resolve, reject) => socket.close(error => error ? reject(error) : resolve()));
  const binary = fileURLToPath(new URL('../../../app/target/debug/examples/explorer_fixture' + (process.platform === 'win32' ? '.exe' : ''), import.meta.url));
  const token=randomBytes(32).toString('hex');
  const child = spawn(binary, [], {
    cwd: root, env: { ...process.env, TYPEQL_ROOT: root, PORT: String(port),TYPEQL_HTTP_ACCESS_TOKEN:token },
    stdio: ['ignore', 'ignore', 'pipe'],
  });
  let errors = '';
  let finished = false;
  child.stderr.on('data', chunk => errors += chunk);
  const exited = new Promise<void>(resolve => {
    child.once('error', error => { errors += String(error); finished = true; resolve(); });
    child.once('exit', () => { finished = true; resolve(); });
  });
  let closing:Promise<void>|undefined;
  const close = () => closing ||= (async () => { child.kill(); await exited; const binary=process.env.TYPEQL_LSP_BIN || fileURLToPath(new URL('../../../app/target/release/typeql-lsp'+(process.platform==='win32'?'.exe':''),import.meta.url));spawnSync(binary,['owner','stop'],{cwd:root,env:{...process.env,TYPEQL_SELECTED_LAUNCHER:'test',TYPEQL_ROOT:root},timeout:8000,stdio:'ignore'}); })();
  const url = `http://127.0.0.1:${port}`;
  for (let attempt = 0; attempt < 200; attempt++) {
    if (finished || child.pid === undefined) break;
    try {
      if ((await fetch(url + '/api/health', { signal: AbortSignal.timeout(500) })).ok) return { url, close, token };
    } catch { /* Wait for the listener. */ }
    await delay(50);
  }
  await close();
  throw new Error('Rust HTTP fixture did not start: ' + errors);
}
