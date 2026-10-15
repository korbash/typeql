// Short-lived LSP launcher. Its only stdout output is the ready service address.
import { spawn } from 'node:child_process';
import { mkdirSync, openSync, closeSync, readFileSync, readlinkSync, realpathSync } from 'node:fs';
import { basename, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { setTimeout as delay } from 'node:timers/promises';
import { settings, workspaceIdentity } from './settings.ts';
import { ensureFrontend, serviceRevision, startupLock } from './freshness.ts';

const root = fileURLToPath(new URL(import.meta.url.includes('/testing/legacy/') ? '../../../../' : '../../', import.meta.url));
const config = settings(root);
const identity = workspaceIdentity(config.root);
mkdirSync(resolve(root, '.typeql'), { recursive: true, mode: 0o700 });
let revision: string;
type Health = { service: string; workspace: string; revision?: string; pid: number };
type Probe = { state: 'ready' | 'stale' | 'occupied' | 'offline'; health?: Health };

async function probe(port: number): Promise<Probe> {
  try {
    const response = await fetch(`http://127.0.0.1:${port}/api/health`, { signal: AbortSignal.timeout(350), redirect: 'error' });
    if (!response.ok) return { state: 'occupied' };
    const data = await response.json() as Health;
    if (data.service !== 'typeql-explorer' || data.workspace !== identity) return { state: 'occupied' };
    return { state: data.revision === revision ? 'ready' : 'stale', health: data };
  } catch (error: any) {
    // A timeout or malformed response can mean a different app owns the port.
    return { state: error.cause?.code === 'ECONNREFUSED' ? 'offline' : 'occupied' };
  }
}

async function stopStale(port: number, health: Health): Promise<boolean> {
  const base = `http://127.0.0.1:${port}`;
  try {
    const session = await fetch(base + '/api/session', { signal: AbortSignal.timeout(1000), redirect: 'error' });
    const { token } = await session.json() as { token: string };
    const response = await fetch(base + '/api/service/stop', {
      method: 'POST', signal: AbortSignal.timeout(1000), redirect: 'error',
      headers: { 'Content-Type': 'application/json', 'X-TypeQL-Token': token },
      body: JSON.stringify({ workspace: identity, revision: health.revision, pid: health.pid }),
    });
    if (response.status === 202) return true;
    if (response.status !== 404) return false;
  } catch { return false; }
  // Migrate servers launched before the version/stop protocol existed. Never
  // signal a PID supplied by another workspace or an unverified executable.
  if (health.revision || process.platform !== 'linux' || !Number.isSafeInteger(health.pid) || health.pid <= 1) return false;
  try {
    const prefix = `/proc/${health.pid}`;
    if (basename(readlinkSync(prefix + '/exe')) !== 'node') return false;
    const cwd = readlinkSync(prefix + '/cwd');
    const command = readFileSync(prefix + '/cmdline', 'utf8').split('\0');
    const script = realpathSync(resolve(root, 'web/server/index.ts'));
    if (!command.slice(1).some(arg => arg && resolve(cwd, arg) === script)) return false;
    const current = await probe(port);
    if (current.state !== 'stale' || current.health?.pid !== health.pid) return false;
    process.kill(health.pid, 'SIGTERM');
    return true;
  } catch { return false; }
}

async function start() {
  await ensureFrontend(root);
  revision = serviceRevision(root);
  for (let port = config.port; port < Math.min(config.port + 10, 65536); port++) {
    let { state, health } = await probe(port);
    if (state === 'stale') {
      if (!await stopStale(port, health!)) continue;
      const deadline = Date.now() + 3000;
      while (state === 'stale' && Date.now() < deadline) {
        await delay(50);
        ({ state } = await probe(port));
      }
    }
    if (state === 'occupied' || state === 'stale') continue;
    if (state === 'offline') {
      const log = openSync(resolve(root, '.typeql/explorer.log'), 'a', 0o600);
      const child = spawn(process.execPath, [resolve(root, 'web/server/index.ts')], {
        cwd: resolve(root, 'web'), detached: true,
        env: { ...process.env, PORT: String(port) },
        stdio: ['ignore', log, log],
      });
      closeSync(log);
      let exited = false;
      child.on('error', () => { exited = true; });
      child.on('exit', () => { exited = true; });
      child.unref();
      const deadline = Date.now() + 3000;
      while (Date.now() < deadline) {
        ({ state } = await probe(port));
        if (state !== 'offline') break;
        if (exited) break;
        await delay(50);
      }
      if (state === 'occupied' || (exited && state !== 'ready')) continue;
      if (state !== 'ready') throw new Error('Explorer не запустился; см. .typeql/explorer.log');
    }
    console.log(JSON.stringify({ url: `http://localhost:${port}` }));
    return;
  }
  throw new Error('Нет свободного порта для TypeQL Explorer');
}

async function launch() {
  const release = await startupLock(root);
  try { await start(); } finally { release(); }
}
launch().catch(error => { console.error(`TypeQL Explorer: ${error.message}`); process.exitCode = 1; });
