import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, mkdir, writeFile, readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { createServer } from 'node:http';
import { once } from 'node:events';

const execute = promisify(execFile);
const binary = process.env.TYPEQL_LSP_BIN || fileURLToPath(new URL('../../app/target/release/typeql-lsp', import.meta.url));
const freshness = pathToFileURL(fileURLToPath(new URL('./build-support.ts', import.meta.url))).href;
async function fixture(t: any) {
  const root = await mkdtemp(join(tmpdir(), 'typeql-rust-freshness-'));
  await writeFile(join(root,'typeql.json'),JSON.stringify({library:'.'}));
  const web = join(root, 'web'), bin = join(root, 'bin');
  await mkdir(join(web, 'src'), { recursive: true }); await mkdir(bin);
  await writeFile(join(web, 'src/main.ts'), 'initial');
  await mkdir(join(web, 'src/nested'));
  await writeFile(join(web, 'src/nested.ts'), 'sibling');
  await writeFile(join(web, 'src/nested/child.ts'), 'child');
  await writeFile(join(web, 'package.json'), '{"type":"module"}');
  await writeFile(join(web, 'package-lock.json'), '{}');
  await writeFile(join(bin, 'npm'), `#!${process.execPath}
import {mkdirSync,writeFileSync,appendFileSync} from 'node:fs';
import {resolve} from 'node:path';
import {frontendRevision,dependencyRevision,buildStampPath} from ${JSON.stringify(freshness)};
const root=resolve(process.cwd(),'..');
if(process.argv[2]==='ci') {
 mkdirSync('node_modules/@angular/cli/bin',{recursive:true});writeFileSync('node_modules/@angular/cli/bin/ng.js','');
 appendFileSync(root+'/.typeql/installs','x');
} else {
 mkdirSync('dist/explorer/browser',{recursive:true});
 writeFileSync('dist/explorer/browser/index.html','<script src="main.js"></script>');
 writeFileSync('dist/explorer/browser/main.js','ready');
 writeFileSync(buildStampPath(root),JSON.stringify({revision:frontendRevision(root),dependencies:dependencyRevision(root)}));
 appendFileSync(root+'/.typeql/builds','x');
 console.log('build output must not enter launcher JSON');
}
`, { mode: 0o755 });
  const listener = createServer(); listener.listen(0, '127.0.0.1'); await once(listener, 'listening');
  const port = (listener.address() as any).port;
  await new Promise<void>(accept => listener.close(() => accept()));
  const env = { ...process.env, PATH: bin, TYPEQL_ROOT: root, PORT: String(port) };
  const pids = new Set<number>();
  t.after(async () => {
    for (const pid of pids) { try { process.kill(pid, 'SIGTERM'); } catch { /* Already replaced. */ } }
    await rm(root, { recursive: true, force: true });
  });
  await mkdir(join(root,'.typeql'),{recursive:true});
  const build = async () => execute(join(bin,'npm'), ['run','build'], {env,cwd:web});
  await build();
  const start = async () => {
    const { stdout } = await execute(binary, ['--web-start'], { env, cwd: root, timeout: 15000 });
    const address = JSON.parse(stdout);
    const health = await (await fetch(address.url + '/api/health')).json() as any;
    pids.add(health.pid);
    return { ...address, health };
  };
  return { root, web, bin, port, env, pids, start, build };
}

test('Rust launcher serializes startup, reuses without Node and refreshes only the owned service', { timeout: 60000 }, async t => {
  const f = await fixture(t);
  const [first, concurrent] = await Promise.all([f.start(), f.start()]);
  assert.equal(first.health.runtime, 'rust');
  assert.match(first.health.revision, /^[a-f0-9]{64}$/);
  assert.equal(concurrent.health.pid, first.health.pid);
  assert.equal(first.url, `http://localhost:${f.port}`);
  assert.equal(await readFile(join(f.root, '.typeql/builds'), 'utf8'), 'x');
  // The explicit build above supplied assets; startup never invokes npm.
  await rm(join(f.bin, 'npm'));
  assert.equal((await f.start()).health.pid, first.health.pid);
  await writeFile(join(f.web, '.env.local'), 'SNOWFLAKE_DATABASE=updated\n');
  const configured = await f.start();
  assert.equal(configured.url, first.url);
  assert.notEqual(configured.health.pid, first.health.pid);
  assert.equal(await readFile(join(f.root, '.typeql/builds'), 'utf8'), 'x');
  // A request for a different PID cannot stop the owned service.
  const { token } = await (await fetch(configured.url + '/api/session')).json() as any;
  const rejected = await fetch(configured.url + '/api/service/stop', { method: 'POST', headers: { 'Content-Type': 'application/json', 'X-TypeQL-Token': token }, body: JSON.stringify({ ...configured.health, pid: configured.health.pid + 1 }) });
  assert.equal(rejected.status, 409);
  assert.equal((await (await fetch(configured.url + '/api/health')).json() as any).pid, configured.health.pid);
});

test('Rust launcher reports stale or missing assets without invoking npm', { timeout: 60000 }, async t => {
  const f = await fixture(t);
  const first = await f.start();
  const rejectsStale=async()=>{
    await assert.rejects(f.start,(error:any)=>/make web-build/.test(error.stderr));
    await assert.rejects(readFile(join(f.root,'.typeql/installs')), {code:'ENOENT'});
  };
  await writeFile(join(f.web, 'src/main.ts'), 'updated');
  await rejectsStale();
  assert.equal(await readFile(join(f.root,'.typeql/builds'),'utf8'),'x');
  await f.build();
  const updated=await f.start();
  assert.equal(updated.url,first.url);assert.notEqual(updated.health.pid,first.health.pid);
  await rm(join(f.web, 'dist/explorer/browser/main.js'));
  await rejectsStale();
  await f.build();await f.start();
  await writeFile(join(f.web, 'package-lock.json'), '{"lockfileVersion":3}');
  await rejectsStale();
  await f.build();await f.start();
  assert.equal(await readFile(join(f.root,'.typeql/builds'),'utf8'),'xxxx');
});

test('Rust launcher retains another workspace on the requested port', { timeout: 30000 }, async t => {
  const f = await fixture(t);
  let stopped = false;
  const other = createServer((req, res) => {
    if (req.url === '/api/service/stop') stopped = true;
    res.setHeader('Content-Type', 'application/json');
    res.end(JSON.stringify({ service: 'typeql-explorer', runtime: 'rust', workspace: 'another-workspace', pid: process.pid }));
  });
  other.listen(f.port, '127.0.0.1'); await once(other, 'listening');
  t.after(() => { other.close(); other.closeAllConnections(); });
  assert.notEqual((await f.start()).url, `http://localhost:${f.port}`);
  assert.equal(stopped, false);
  assert.equal(other.listening, true);
});

test('Rust launcher keeps the port when its stopping service resets health probes', { timeout: 30000 }, async t => {
  const f = await fixture(t);
  const first = await f.start();
  const { token } = await (await fetch(first.url + '/api/session')).json() as any;
  const stop = await fetch(first.url + '/api/service/stop', {
    method: 'POST', headers: { 'Content-Type': 'application/json', 'X-TypeQL-Token': token },
    body: JSON.stringify(first.health),
  });
  assert.equal(stop.status, 202);
  await stop.json();
  const deadline = Date.now() + 5000;
  while (true) {
    try { await fetch(first.url + '/api/health', { signal: AbortSignal.timeout(500) }); }
    catch { break; }
    assert.ok(Date.now() < deadline, 'fixture server did not stop');
    await new Promise(resolve => setTimeout(resolve, 25));
  }
  let stopping = false, resets = 0;
  const retiring = createServer((req, res) => {
    if (stopping) { resets++; res.destroy(); return; }
    res.setHeader('Content-Type', 'application/json');
    if (req.url === '/api/health') res.end(JSON.stringify({ ...first.health, revision: 'retiring' }));
    else if (req.url === '/api/session') res.end(JSON.stringify({ token: 'fixture' }));
    else if (req.url === '/api/service/stop') {
      assert.equal(req.headers['x-typeql-token'], 'fixture');
      stopping = true;
      res.statusCode = 202;
      res.end(JSON.stringify({ stopping: true }));
      setTimeout(() => { retiring.close(); retiring.closeAllConnections(); }, 200);
    } else { res.statusCode = 404; res.end('{}'); }
  });
  t.after(() => { if (retiring.listening) retiring.close(); retiring.closeAllConnections(); });
  retiring.listen(f.port, '127.0.0.1');
  await once(retiring, 'listening');
  const replacement = await f.start();
  assert.ok(resets > 0, 'the shutdown fixture must reset at least one probe');
  assert.equal(replacement.url, first.url);
  assert.equal(replacement.health.runtime, 'rust');
});
