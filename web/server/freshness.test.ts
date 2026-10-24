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
  t.after(async () => {
    // Stop the service created for this unique fixture before removing its
    // directory; its warm semantic owner can otherwise recreate log files.
    try {await execute(binary,['owner','stop'],{env,cwd:root,timeout:15000});}catch{/* No live owner. */}
    await rm(root, { recursive: true, force: true, maxRetries:10, retryDelay:100 });
  });
  await mkdir(join(root,'.typeql'),{recursive:true});
  const build = async () => execute(join(bin,'npm'), ['run','build'], {env,cwd:web});
  await build();
  const start = async () => {
    let stdout:string;
    try {({stdout}=await execute(binary, ['--web-start'], { env, cwd: root, timeout: 15000 }));}
    catch(error:any){error.message+='\n'+await readFile(join(root,'.typeql/explorer.log'),'utf8').catch(()=> '');throw error;}
    const address = JSON.parse(stdout);address.url=address.origin;
    const health = await (await fetch(address.url + '/api/health')).json() as any;
    return { ...address, health };
  };
  return { root, web, bin, port, env, start, build };
}

async function stopOwned(service:any,f:any) {
  await execute(binary,['owner','stop'],{env:f.env,cwd:f.root,timeout:15000});
  const deadline=Date.now()+5000;
  while(true){try{await fetch(service.url+'/api/health',{signal:AbortSignal.timeout(300)});}catch{return;}assert.ok(Date.now()<deadline);await new Promise(resolve=>setTimeout(resolve,20));}
}
test('Rust launcher serializes startup and rejects a stale service without stopping it', { timeout: 60000 }, async t => {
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
  await assert.rejects(f.start,(error:any)=>/несовместимый Explorer/.test(error.stderr));
  assert.equal((await (await fetch(first.url+'/api/health')).json() as any).pid,first.health.pid);
  await stopOwned(first,f);
  const configured = await f.start();
  assert.equal(configured.url, first.url);
  assert.notEqual(configured.health.pid, first.health.pid);
  assert.equal(await readFile(join(f.root, '.typeql/builds'), 'utf8'), 'x');
  // A request for a different PID cannot stop the owned service.
  const { token } = await (await fetch(configured.url + '/api/session',{headers:{'X-TypeQL-Token':configured.access_token}})).json() as any;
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
  await assert.rejects(f.start,(error:any)=>/несовместимый Explorer/.test(error.stderr));
  await stopOwned(first,f);
  const updated=await f.start();
  assert.equal(updated.url,first.url);assert.notEqual(updated.health.pid,first.health.pid);
  await rm(join(f.web, 'dist/explorer/browser/main.js'));
  await rejectsStale();
  await f.build();await stopOwned(updated,f);const rebuilt=await f.start();
  await writeFile(join(f.web, 'package-lock.json'), '{"lockfileVersion":3}');
  await rejectsStale();
  await f.build();await stopOwned(rebuilt,f);await f.start();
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

test('Rust owner never uses HTTP discovery or stops an unauthenticated endpoint', { timeout: 30000 }, async t => {
  const f = await fixture(t);
  const first = await f.start();
  await stopOwned(first,f);
  let stopping = false, resets = 0, requests = 0;
  const retiring = createServer((req, res) => {
    requests++;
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
  const restarted=await f.start();
  assert.notEqual(restarted.url,first.url);
  assert.equal(requests,0,'a TCP response cannot identify a workspace owner');
  assert.equal(stopping,false);assert.equal(resets,0);
  assert.equal(retiring.listening,true);
});
