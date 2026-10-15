import test from 'node:test';
import assert from 'node:assert/strict';
import { cp, mkdir, mkdtemp, readFile, rm, stat, utimes, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { setTimeout as delay } from 'node:timers/promises';
import { CodeWorkspace } from './testing/legacy/code.ts';

test('saved workspace rebuilds only for changed inputs, never reuses responses, retries edits during evaluation and keeps warm work after subscriber cancellation', {timeout:30000}, async t => {
  const repository = fileURLToPath(new URL('../../', import.meta.url));
  const root = await mkdtemp(join(tmpdir(), 'typeql-workspace-'));
  await mkdir(join(root, 'lua/sample'), {recursive:true});
  await mkdir(join(root, 'scripts')); await mkdir(join(root, 'lsp/target/release'), {recursive:true});
  await writeFile(join(root,'typeql.json'),JSON.stringify({entrypoint:'sample.project'}));
  await cp(join(repository, 'lua/typeql'), join(root, 'lua/typeql'), {recursive:true});
  await cp(join(repository, 'scripts/typeql-lsp-worker.lua'), join(root, 'scripts/typeql-lsp-worker.lua'));
  await cp(join(repository, 'lsp/target/release/typeql-lsp'), join(root, 'lsp/target/release/typeql-lsp'));
  await writeFile(join(root, 'external.lua'), "return 'String'");
  await writeFile(join(root, 'lua/sample/project.lua'), `
local tq=require('typeql')
local kind=require('external')
return function()
  local f=assert(io.open('builds','a')); f:write('x'); f:close()
  local project=tq.project()
  local model=project:dimension{name='Model',metrics={field=tq.returns(tq[kind])}}

  return {project=project,base={Model=model},dimensions={},tables={},metrics={},queries={}}
end
`);
  // Instrument the fixture's dispatcher, keeping the actual worker and inspection.
  const dispatcher = join(root, 'lua/typeql/explorer.lua');
  await writeFile(dispatcher, (await readFile(dispatcher, 'utf8')).replace('function M.run(registry, args, request)', `function M.run(registry, args, request)
    local calls=assert(io.open('calls','a')); calls:write('x'); calls:close()
    if args[1]=='--slow' or args[1]=='--delayed' then
      local marker=assert(io.open('running','w')); marker:write('ready'); marker:close()
      os.execute(args[1]=='--slow' and 'sleep 10' or 'sleep 0.2')
      args={'base.Model.field','--inspect'}
    end
  `));
  const workspace = new CodeWorkspace(root);
  t.after(async()=>{workspace.close();await rm(root,{recursive:true,force:true});});
  const request = (args:string[], signal = new AbortController().signal) => workspace.explore(args, signal);
  const builds = async() => (await readFile(join(root,'builds'),'utf8')).length;
  const calls = async() => (await readFile(join(root,'calls'),'utf8')).length;
  const waitRunning = async() => { for(let i=0;i<200;i++){try{await stat(join(root,'running'));return;}catch{}await delay(10);}throw Error('Worker did not start'); };
  assert.equal((await request(['base.Model.field','--inspect'])).typeLabel, 'String');
  assert.equal(await builds(),1);
  const before = await calls();
  await request(['base.Model.field','--inspect']); await request(['base.Model.field','--inspect']);
  assert.equal(await calls(),before+2); assert.equal(await builds(),1);
  const count = await calls();
  await Promise.all(Array.from({length:3},()=>request(['base.Model.field','--inspect'])));
  assert.equal(await calls(),count+1);
  const external = join(root,'external.lua'), original = await stat(external);
  await writeFile(external,"return 'Number'"); await utimes(external,original.atime,original.mtime);
  assert.equal((await request(['base.Model.field','--inspect'])).typeLabel,'Number');
  assert.equal(await builds(),2);

  const during = request(['--delayed']);
  await waitRunning(); await writeFile(external,"return 'String'");
  assert.equal((await during).typeLabel,'String'); assert.equal(await builds(),3);
  await rm(join(root,'running'));
  const controller = new AbortController();
  const slow = request(['--slow'],controller.signal);
  const cancelled = assert.rejects(slow,/отменён/);
  await waitRunning(); const start=Date.now(); controller.abort(); await cancelled;
  const joined=await request(['--slow']);
  assert.equal(joined.typeLabel,'String');
  assert.ok(Date.now()-start>=8000,'cancellation detaches the subscriber and preserves the shared computation');
  assert.equal(await builds(),3,'cancellation keeps the loaded model');
  assert.equal((await request(['base.Model.field','--inspect'])).typeLabel,'String');

  await writeFile(external,"error('broken input')");
  await assert.rejects(request(['base.Model.field','--inspect']),/broken input/);
  await writeFile(external,"return 'Number'");
  assert.equal((await request(['base.Model.field','--inspect'])).typeLabel,'Number');
});
