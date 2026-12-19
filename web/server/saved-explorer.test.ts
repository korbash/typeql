import {createHash} from 'node:crypto';
import test from 'node:test';
import assert from 'node:assert/strict';
import {mkdtemp,mkdir,writeFile,rm} from 'node:fs/promises';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
import {fileURLToPath} from 'node:url';
import {startServer} from './testing/server.ts';
import {selectorFromUrl,objectAddress} from '../shared/address.ts';

test('HTTP saved Explorer opens the chosen declaration without physical bindings',async t=>{
 const root=await mkdtemp(join(tmpdir(),'typeql-saved-explorer-'));
 const repository=fileURLToPath(new URL('../../',import.meta.url));
 await mkdir(join(root,'lua/sample'),{recursive:true});
 await writeFile(join(root,'typeql.json'),JSON.stringify({library:repository}));
 const source=`local ns=tq.namespace('sample')
ns.Model=tq.dimension(tq.Number);local Row=ns.Model:with_namespace(ns);Row:declare('raw',tq.String)
local metric=Row.raw
--- First name
Row.first=metric
--- Second name
Row.second=metric
return true
`;
 await writeFile(join(root,'lua/sample/project.lua'),source);
 const app=await startServer(root);
 t.after(async()=>{await app.close();await rm(root,{recursive:true,force:true});});
 const post=(path:string,body:any)=>fetch(app.url+'/api'+path,{method:'POST',headers:{'Content-Type':'application/json','X-TypeQL-Token':app.token},body:JSON.stringify(body)});
 const selectors=[];
 const declaration=(lua:string,name:string)=>{
  const line=lua.split('\n').indexOf('Row.'+name+'=metric');
  assert.notEqual(line,-1,name);
  return {line,character:'Row.'.length};
 };
 for(const name of ['first','second']){
  const position=declaration(source,name);
  const hover=await post('/code/lsp',{sourceHash:createHash('sha256').update(source).digest('hex'),operation:'hover',path:'lua/sample/project.lua',position});
  assert.equal(hover.status,200,await hover.clone().text());
  const text=(await hover.json() as any).contents?.value || '';
  assert.ok(text.includes('[Открыть в TypeQL]('+app.url+'/metric/sample/'+name+'#typeql-token='+app.token+')'));
  assert.ok(text.includes('[Весь проект]('+app.url+'/#typeql-token='+app.token+')'));
  const link=text.match(/\[Исследовать объявление в вебе ↗\]\(([^)]+)\)/)?.[1];assert.ok(link,text);
  const target=new URL(link);assert.equal(target.port,new URL(app.url).port);assert.equal(target.hash,'#typeql-token='+app.token);
  const selector=selectorFromUrl(link);selectors.push(selector);
  assert.equal(selector.saved?.name,name);assert.ok(objectAddress(selector).startsWith('/c/'));
  assert.equal(typeof selector.saved?.domain,'string');assert.ok(selector.saved?.domain);
  const page=await fetch(app.url+objectAddress(selector));assert.equal(page.status,200);assert.match(page.headers.get('content-type') || '',/text\/html/);
  const open=()=>post('/explorer/open',{selector,options:{kind:'graph',direction:'out',depth:1}});
  const response=await open();
  assert.equal(response.status,200,await response.clone().text());
  const opened=await response.json() as any;
  assert.equal(opened.document.name,name);assert.equal(opened.document.description,name==='first'?'First name':'Second name');
  assert.equal(opened.document.typeLabel,'String');assert.ok(opened.document.source.name);
  assert.equal(opened.document.definition.line,position.line+1);assert.deepEqual(opened.document.saved,selector.saved);
  assert.ok(Array.isArray(opened.view.nodes));
  // A logical declaration can be opened even without physical storage.
  const sql=await post('/compile',{selector});
  assert.equal(sql.status,422);
  assert.doesNotMatch(await sql.text(),/requires the request file scope/);
  const reopened=await open();
  assert.equal(reopened.status,200,await reopened.clone().text());
  const document=(await reopened.json() as any).document;
  assert.equal(document.typeLabel,'String');
  assert.deepEqual(document.saved,selector.saved);
 }
 assert.equal(selectors[0].saved?.cell,selectors[1].saved?.cell);
 assert.equal(selectors[0].saved?.domain,selectors[1].saved?.domain);
 const staleDomain=await post('/explorer/open',{selector:{saved:{...selectors[0].saved,domain:'0'.repeat(64)}}});
 assert.equal(staleDomain.status,422);assert.match(await staleDomain.text(),/удалено или изменено/);
 // The address is local to its owning Store. The full URL and capability bind
 // the same Cell/Name in another workspace to that workspace's own metadata.
 const otherRoot=await mkdtemp(join(tmpdir(),'typeql-saved-other-'));
 await mkdir(join(otherRoot,'lua/sample'),{recursive:true});
 await writeFile(join(otherRoot,'typeql.json'),JSON.stringify({library:repository}));
 const otherSource=source.replace('--- First name','\n\n--- Other store name');
 await writeFile(join(otherRoot,'lua/sample/project.lua'),otherSource);
 const other=await startServer(otherRoot);
 t.after(async()=>{await other.close();await rm(otherRoot,{recursive:true,force:true});});
 const otherPost=(body:any,token=other.token)=>fetch(other.url+'/api/explorer/open',{method:'POST',headers:{'Content-Type':'application/json','X-TypeQL-Token':token},body:JSON.stringify(body)});
 assert.notEqual(other.token,app.token);assert.notEqual(new URL(other.url).port,new URL(app.url).port);
 const otherOpen=await otherPost({selector:selectors[0]});assert.equal(otherOpen.status,200,await otherOpen.clone().text());
 const otherDoc=(await otherOpen.json() as any).document;
 assert.deepEqual(otherDoc.saved,selectors[0].saved);assert.equal(otherDoc.definition.line,declaration(otherSource,'first').line+1);assert.equal(otherDoc.description,'Other store name');
 const wrongCapability=await otherPost({selector:selectors[0]},app.token);assert.equal(wrongCapability.status,403);
 const mixed=await post('/explorer/open',{selector:{...selectors[0],path:'other'}});assert.equal(mixed.status,400);
 const old=await post('/explorer/open',{selector:{locator:{uri:'file:///old.lua',position:{line:0,character:0},anchor:'0000000000000000'}}});
 assert.equal(old.status,400);assert.match(await old.text(),/Выберите актуальную модель или выражение/);
 const mixedLocator=await post('/compile',{selector:{path:'base.Model',locator:{uri:'file:///old.lua'}}});
 assert.equal(mixedLocator.status,400);
});
