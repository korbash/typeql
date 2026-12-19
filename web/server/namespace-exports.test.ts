import {createHash} from 'node:crypto';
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
 await writeFile(join(root,'typeql.json'),JSON.stringify({library}));
 const source=`local core=tq.namespace('core')
core.Row=tq.dimension(tq.Number)
local Row=core.Row
Row:with_namespace(core):declare('visible',tq.Number)
tq.use(core)
local local_only=Row.visible+1
return Row
`;
 await writeFile(join(root,'project.lua'),source);
 app=await startServer(root);
 const lines=source.split('\n');
 const complete=async(prefix:string)=>{
  const line=lines.findIndex(text=>text.startsWith(prefix));
  assert.notEqual(line,-1,prefix);
  const character=prefix.length;
  const response=await fetch(app!.url+'/api/code/lsp',{method:'POST',headers:{'Content-Type':'application/json','X-TypeQL-Token':app!.token},
   body:JSON.stringify({sourceHash:createHash('sha256').update(source).digest('hex'),operation:'completion',path:'project.lua',position:{line,character}})});
  assert.equal(response.status,200,await response.clone().text());
  const output=await response.json() as {items:{label:string,documentation?:{value:string}}[]};
  const item=output.items.find(item=>item.label===(prefix.endsWith('core.')?'Row':'visible'));
  const path=prefix.endsWith('core.')?'/m/core.Row':'/metric/core/visible';
  assert.ok(item?.documentation?.value.includes(app!.url+path+'#typeql-token='+app!.token),path);
  return output.items.map(item=>item.label);
 };
 assert.deepEqual(await complete('local Row=core.'),['Row']);
 const metrics=await complete('local local_only=Row.');
 assert.ok(metrics.includes('visible'));
 assert.ok(!metrics.includes('local_only'));
});
