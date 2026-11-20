import test from 'node:test';
import assert from 'node:assert/strict';
import {mkdtemp,rm,writeFile} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {startServer} from './testing/server.ts';

test('explicit namespace exports are visible and ordinary Lua metrics introduce no names',async t=>{
 const root=await mkdtemp(join(tmpdir(),'typeql-namespace-exports-'));
 const library=fileURLToPath(new URL('../../',import.meta.url));
 let app:Awaited<ReturnType<typeof startServer>>|undefined;
 t.after(async()=>{await app?.close();await rm(root,{recursive:true,force:true});});
 await writeFile(join(root,'typeql.json'),JSON.stringify({entrypoint:'project',library}));
 await writeFile(join(root,'project.lua'),`local tq=require('typeql')
local core=tq.namespace('core')
core.Row=tq.dimension(tq.Number)
local Row=core.Row
Row.with_namespace(core):declare('visible',tq.Number)
tq.use(core)
local local_only=Row.visible+1
return Row
`);
 app=await startServer(root);
 const complete=async(line:number,character:number)=>{
  const response=await fetch(app!.url+'/api/code/lsp',{method:'POST',headers:{'Content-Type':'application/json','X-TypeQL-Token':app!.token},
   body:JSON.stringify({operation:'completion',path:'project.lua',position:{line,character}})});
  assert.equal(response.status,200,await response.clone().text());
  const output=await response.json() as {items:{label:string}[]};
  return output.items.map(item=>item.label);
 };
 assert.deepEqual(await complete(3,'local Row=core.'.length),['Row']);
 const metrics=await complete(6,'local local_only=Row.'.length);
 assert.ok(metrics.includes('visible'));
 assert.ok(!metrics.includes('local_only'));
});
