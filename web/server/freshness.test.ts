import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, mkdir, copyFile, writeFile, readFile, rm, appendFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { resolve, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { execFile, spawn } from 'node:child_process';
import { promisify } from 'node:util';
import { createServer } from 'node:http';
import { once } from 'node:events';
import { workspaceIdentity } from './testing/legacy/settings.ts';

const execute = promisify(execFile);
const serverRoot = fileURLToPath(new URL('./testing/legacy/', import.meta.url));

async function fixture(t: any) {
  const root = await mkdtemp(join(tmpdir(), 'typeql-web-freshness-'));
  const web = join(root, 'web'), server = join(web, 'server'), bin = join(root, 'bin');
  const pids = new Set<number>();
  t.after(async () => {
    for (const pid of pids) { try { process.kill(pid, 'SIGTERM'); } catch { /* Already replaced. */ } }
    await rm(root, { recursive: true, force: true });
  });
  await mkdir(server, { recursive: true }); await mkdir(bin);
  await mkdir(join(web, 'src')); await writeFile(join(web, 'src/main.ts'), 'initial');
  for (const name of ['start.ts', 'settings.ts', 'freshness.ts']) await copyFile(join(serverRoot, name), join(server, name));
  await writeFile(join(web, 'package.json'), JSON.stringify({ type: 'module' }));
  await writeFile(join(web, 'package-lock.json'), '{}');
  await writeFile(join(bin, 'npm'), `#!${process.execPath}
import {mkdirSync,writeFileSync,appendFileSync} from 'node:fs';
import {resolve} from 'node:path';
const root=resolve(process.cwd(),'..');
const {frontendRevision,dependencyRevision,buildStampPath}=await import(root+'/web/server/freshness.ts');
if(process.argv[2]==='ci') {
  mkdirSync('node_modules/@angular/cli/bin',{recursive:true});writeFileSync('node_modules/@angular/cli/bin/ng.js','');
  appendFileSync(root+'/.typeql/installs','x');
} else {
  mkdirSync('dist/explorer/browser',{recursive:true});
  writeFileSync('dist/explorer/browser/index.html','<script src="main.js"></script>');
  writeFileSync('dist/explorer/browser/main.js','console.log("ready")');
  writeFileSync(buildStampPath(root),JSON.stringify({revision:frontendRevision(root),dependencies:dependencyRevision(root)}));
  appendFileSync(root+'/.typeql/builds','x');
}
`, { mode: 0o755 });
  await writeFile(join(server, 'index.ts'), `
import {createServer} from 'node:http';
import {createApp} from ${JSON.stringify(pathToFileURL(join(serverRoot, 'app.ts')).href)};
import {settings,workspaceIdentity} from './settings.ts';
const root=${JSON.stringify(root)}, config=settings(root);
let app;
if(process.env.TYPEQL_TEST_LEGACY==='1') {
 app=createServer((req,res)=>{
  const value=req.url==='/api/health'?{service:'typeql-explorer',workspace:workspaceIdentity(root),pid:process.pid}:req.url==='/api/session'?{token:'legacy'}:{error:'API route не найден'};
  res.writeHead(req.url==='/api/health'||req.url==='/api/session'?200:404,{'Content-Type':'application/json'});res.end(JSON.stringify(value));
 });
} else app=createApp({root,staticDir:config.staticDir,
 backend:{databases:async()=>[],execute:async()=>{throw Error('SQL must not run');}},
 onStop:()=>{app.close();app.closeAllConnections();}});
app.listen(config.port,'127.0.0.1');
`);
  const listener = createServer(); listener.listen(0, '127.0.0.1'); await once(listener, 'listening');
  const port = (listener.address() as any).port; await new Promise<void>(accept => listener.close(() => accept()));
  const env = { ...process.env, PATH: bin + ':' + process.env.PATH, PORT: String(port), TYPEQL_PREVIEW_DIR: join(root, '.typeql/previews') };
  const start = async () => {
    const { stdout } = await execute(process.execPath, [join(server, 'start.ts')], { env, timeout: 10000 }).catch(async error => {
      error.message += '\n' + await readFile(join(root, '.typeql/explorer.log'), 'utf8').catch(() => 'No launcher log');
      throw error;
    });
    const service = JSON.parse(stdout);
    const health = await (await fetch(service.url + '/api/health')).json() as any;
    pids.add(health.pid);
    return { ...service, health };
  };
  return { root, web, server, env, port, pids, start };
}

test('LSP launcher builds once, reuses current web, replaces stale backend and rebuilds changed or missing frontend', { timeout: 30000 }, async t => {
  const f = await fixture(t);
  const [first, simultaneous] = await Promise.all([f.start(), f.start()]);
  assert.equal(simultaneous.health.pid, first.health.pid);
  assert.equal(first.url, `http://localhost:${f.port}`);
  assert.match(first.health.revision, /^[a-f0-9]{64}$/);
  assert.equal((await f.start()).health.pid, first.health.pid);
  assert.equal(await readFile(join(f.root, '.typeql/builds'), 'utf8'), 'x');
  await appendFile(join(f.server, 'index.ts'), '\n// Updated backend\n');
  const updated = await f.start();
  assert.equal(updated.url, first.url);
  assert.notEqual(updated.health.pid, first.health.pid);
  assert.notEqual(updated.health.revision, first.health.revision);
  assert.equal(await readFile(join(f.root, '.typeql/builds'), 'utf8'), 'x');
  await writeFile(join(f.web, 'src/main.ts'), 'updated');
  const rebuilt = await f.start();
  assert.equal(rebuilt.url, first.url);
  assert.notEqual(rebuilt.health.pid, updated.health.pid);
  assert.equal(await readFile(join(f.root, '.typeql/builds'), 'utf8'), 'xx');
  assert.equal(await readFile(join(f.root, '.typeql/installs'), 'utf8'), 'x');
  await rm(join(f.web, 'dist/explorer/browser/main.js'));
  await f.start();
  assert.equal(await readFile(join(f.root, '.typeql/builds'), 'utf8'), 'xxx');
  assert.equal((await fetch(first.url + '/main.js')).status, 200);
  await writeFile(join(f.web, 'package-lock.json'), '{"lockfileVersion":3}');
  const dependencies = await f.start();
  assert.equal(await readFile(join(f.root, '.typeql/installs'), 'utf8'), 'xx');
  assert.equal(await readFile(join(f.root, '.typeql/builds'), 'utf8'), 'xxxx');
  await writeFile(join(f.web, '.env.local'), 'SNOWFLAKE_DATABASE=updated\n');
  const configured = await f.start();
  assert.equal(configured.url, first.url);
  assert.notEqual(configured.health.pid, dependencies.health.pid);
  assert.equal(await readFile(join(f.root, '.typeql/builds'), 'utf8'), 'xxxx');
});

test('launcher leaves another workspace on the requested port running', { timeout: 15000 }, async t => {
  const f = await fixture(t);
  let stopped = false;
  const other = createServer((req, res) => {
    if (req.url === '/api/service/stop') stopped = true;
    res.setHeader('Content-Type', 'application/json');
    res.end(JSON.stringify({ service: 'typeql-explorer', workspace: workspaceIdentity('/another/project'), pid: process.pid }));
  });
  other.listen(f.port, '127.0.0.1'); await once(other, 'listening');
  t.after(() => { other.close(); other.closeAllConnections(); });
  assert.notEqual((await f.start()).url, `http://localhost:${f.port}`);
  assert.equal(stopped, false);
  assert.equal(other.listening, true);
});

test('launcher upgrades an owned legacy Node server on the same port', { skip: process.platform !== 'linux', timeout: 15000 }, async t => {
  const f = await fixture(t);
  const old = spawn(process.execPath, [join(f.server, 'index.ts')], { env: { ...f.env, TYPEQL_TEST_LEGACY: '1' }, stdio: 'ignore' });
  f.pids.add(old.pid!);
  for (let attempt = 0; attempt < 100; attempt++) {
    try { if ((await fetch(`http://localhost:${f.port}/api/health`)).ok) break; } catch { /* Starting. */ }
    await new Promise(accept => setTimeout(accept, 20));
  }
  const upgraded = await f.start();
  assert.equal(upgraded.url, `http://localhost:${f.port}`);
  assert.notEqual(upgraded.health.pid, old.pid);
  assert.match(upgraded.health.revision, /^[a-f0-9]{64}$/);
});
