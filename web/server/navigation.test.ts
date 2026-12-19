import test from 'node:test';
import assert from 'node:assert/strict';
import {mkdtemp,mkdir,rm,writeFile} from 'node:fs/promises';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {fileURLToPath} from 'node:url';
import {startServer} from './testing/server.ts';

test('full file navigation is bound to saved bytes and the list follows module membership', async t=>{
  const root=await mkdtemp(join(tmpdir(),'typeql-full-file-'));
  const library=fileURLToPath(new URL('../../',import.meta.url));
  await writeFile(join(root,'typeql.json'),JSON.stringify({library}));
  await writeFile(join(root,'.gitignore'),'hidden.lua\n');
  await writeFile(join(root,'hidden.lua'),'return true');
  await mkdir(join(root,'.folder'));
  await writeFile(join(root,'.folder','more.lua'),'return true');
  const app=await startServer(root);
  t.after(async()=>{await app.close();await rm(root,{recursive:true,force:true});});
  const headers={'X-TypeQL-Token':app.token,'Content-Type':'application/json'};
  const get=async(path:string)=>(await fetch(app.url+'/api/code/'+path,{headers})).json();
  assert.deepEqual(await get('files'),['.folder/more.lua','hidden.lua']);
  const path='model.lua', file=join(root,path);
  const save=(value:string)=>writeFile(file,'local abc = 123\nlocal xyz = 456\nreturn '+value);
  await save('abc');
  assert.deepEqual(await get('files'),['.folder/more.lua','hidden.lua',path]);
  const read=async()=>await get('file?path='+path) as {sourceHash:string};
  const source=await read();
  const definition=(sourceHash:string)=>fetch(app.url+'/api/code/lsp',{method:'POST',headers,
    body:JSON.stringify({path,sourceHash,operation:'definition',position:{line:2,character:8}})});
  const line=async(hash:string)=>((await (await definition(hash)).json()) as {range:{start:{line:number}}}).range.start.line;
  assert.equal(await line(source.sourceHash),0);
  await save('xyz');
  assert.equal((await definition(source.sourceHash)).status,409);
  assert.equal(await line((await read()).sourceHash),1);
});
