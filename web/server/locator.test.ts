import test from 'node:test';
import assert from 'node:assert/strict';
import {mkdir,mkdtemp,readFile,writeFile,rm,readdir} from 'node:fs/promises';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
import {fileURLToPath,pathToFileURL} from 'node:url';
import {once} from 'node:events';
import {spawn} from 'node:child_process';
import {startServer} from './testing/server.ts';
import {selectorFromUrl,objectAddress} from '../shared/address.ts';

test('saved locators distinguish equal local names, follow saves and survive client restarts',{timeout:120000,skip:'Step5: legacy physical SQL/callable fixture; saved-open and old locator rejection are active in saved-explorer.test.ts'},async t=>{
 const repository=fileURLToPath(new URL('../../',import.meta.url)),root=await mkdtemp(join(tmpdir(),'typeql-locator-'));
 await mkdir(join(root,'lua/sample'),{recursive:true});
 await writeFile(join(root,'typeql.json'),JSON.stringify({entrypoint:'sample.project',library:repository}));
 await writeFile(join(root,'lua/sample/project.lua'),`local tq=require('typeql')
return function()
 local p=tq.project()
 local Model=p:dimension{name='Model',identity=tq.Number,metrics={value=tq.returns(tq.Number)}}
 Model:from(Model:materialized_as{database='test',table='models'})
 return {project=p,base={Model=Model},dimensions={},tables={},metrics={},queries={}}
end
`);
 const file=join(root,'consumer.lua'),uri=pathToFileURL(file).href;
 const source=`local p=require('sample.project')()
do
 local value=p.base.Model
 local selected=value:select{'id'}
 local result=selected
end
do
 local value=p.base.Model
 local selected=value:select{'value'}
 local result=selected
end
`;
 await writeFile(file,source);
 const app=await startServer(root);
 let restartClose:(()=>Promise<void>)|undefined;
 const base=app.url,token=app.token;
 const access=(url:string,init:RequestInit={})=>{const headers=new Headers(init.headers);headers.set('X-TypeQL-Token',token);return fetch(url,{...init,headers});};
 const child=spawn(join(repository,'app/target/release/typeql-lsp'+(process.platform==='win32'?'.exe':'')),['--stdio'],{cwd:root,env:{...process.env,TYPEQL_SELECTED_LAUNCHER:'test',TYPEQL_ROOT:root,TYPEQL_EXPLORER_AUTOSTART:'0',TYPEQL_EXPLORER_URL:base,TYPEQL_EXPLORER_TOKEN:token},stdio:['pipe','pipe','pipe']});
 t.after(async()=>{child.kill();await app.close();await restartClose?.();await rm(root,{recursive:true,force:true});});
 let lspErrors='';child.stderr.on('data',chunk=>lspErrors+=chunk);
 let bytes=Buffer.alloc(0),seq=0;const pending=new Map<number,{resolve:(v:any)=>void,reject:(e:Error)=>void,timer:ReturnType<typeof setTimeout>}>();let saveAck:(()=>void)|undefined;
 child.stdout.on('data',chunk=>{bytes=Buffer.concat([bytes,chunk]);while(true){const end=bytes.indexOf('\r\n\r\n');if(end<0)break;const length=Number(bytes.subarray(0,end).toString().match(/Content-Length: (\d+)/i)?.[1]);if(bytes.length<end+4+length)break;const message=JSON.parse(bytes.subarray(end+4,end+4+length).toString());bytes=bytes.subarray(end+4+length);if(message.method==='typeql/saved'&&message.params.uri===uri){saveAck?.();saveAck=undefined;}const waiting=pending.get(message.id);if(waiting){clearTimeout(waiting.timer);waiting.resolve(message);pending.delete(message.id);}}});
 const send=(method:string,params:any,id?:number)=>{const body=JSON.stringify({jsonrpc:'2.0',method,params,...(id?{id}:{})});child.stdin.write('Content-Length: '+Buffer.byteLength(body)+'\r\n\r\n'+body);};
 const rpc=(method:string,params:any)=>new Promise<any>((resolve,reject)=>{const id=++seq,timer=setTimeout(()=>{pending.delete(id);reject(new Error('LSP deadline: '+method+'; '+lspErrors));},30000);pending.set(id,{resolve,reject,timer});send(method,params,id);});
 const save=async(value:string)=>{await writeFile(file,value);await new Promise<void>((resolve,reject)=>{const timer=setTimeout(()=>{saveAck=undefined;reject(new Error('save acknowledgement'));},10000);saveAck=()=>{clearTimeout(timer);resolve();};send('textDocument/didSave',{textDocument:{uri}});});};
 const post=(path:string,body:any)=>access(base+path,{method:'POST',headers:{'Content-Type':'application/json','X-TypeQL-Token':token},body:JSON.stringify(body)});
 const hover=async(line:number)=>{const r=await rpc('textDocument/hover',{textDocument:{uri},position:{line,character:15}});assert.ok(r.result?.contents?.value,JSON.stringify(r));const link=r.result.contents.value.match(/\[Открыть SQL и результат ↗\]\(([^)]+)\)/);assert.ok(link,JSON.stringify(r));return selectorFromUrl(link[1]);};
 await rpc('initialize',{});send('textDocument/didOpen',{textDocument:{uri,text:source,version:1}});
 const warm=await(await access(base+'/api/explorer/resource')).json() as any;
 const first=await hover(4),second=await hover(9);
 assert.notDeepEqual(first.locator,second.locator);
 const compile=async(selector:any)=>{const response=await post('/api/compile',{selector});assert.equal(response.status,200,await response.clone().text());return response.json() as any;};
 const a=await compile(first),b=await compile(second);assert.notEqual(a.sql,b.sql);
 assert.ok(!a.sql.includes('"value"'),'first local selection must not include the second selection');assert.ok(b.sql.includes('"value"'));
 const openedResponse=await post('/api/explorer/open',{selector:first,compact:true,documentUrl:'/e/live?inspect=1',options:{kind:'graph',direction:'out',depth:1}});
 assert.equal(openedResponse.status,200,await openedResponse.clone().text());const opened=await openedResponse.json() as any;
 assert.equal(opened.document.sourceFiles,undefined);assert.equal(typeof opened.version,'string');
 assert.ok(first.locator && !('provider' in first.locator));
 for(const kind of ['types','graph']){const view=await post('/api/explorer/view',{selector:first,options:{kind,direction:'both',depth:1}});assert.equal(view.status,200,await view.clone().text());assert.ok((await view.json() as any).view.nodes);}
 // Unsaved editor text never becomes a model input.
 send('textDocument/didChange',{textDocument:{uri,version:2},contentChanges:[{text:source.replace("{'id'}","{'value'}")}]});
 assert.equal((await compile(first)).sql,a.sql);
 const changed=source.replace("{'id'}","{'value'}");await save(changed);
 const updated=await compile(first);assert.notEqual(updated.sql,a.sql);
 const code=await(await access(base+'/api/code/file?'+new URLSearchParams({path:'consumer.lua'}))).json() as any;
 assert.equal(code.source,changed);
 // Current callable invocation, SQL parameters and a description with no SQL.
 const extra=source+`do
 local selected=p.base.Model:filter(p.base.Model.id:eq(p.base.Model.id:parameter('minimum','Minimum id')))
 local result=selected
end
local function build(options) return p.base.Model:select(options.fields) end
local result=build
do
 local Unbound=p.project:dimension('Unbound')
 local result=Unbound
end
`;
 await save(extra);
 const parameterized=await hover(13);const parameterQuery=await compile(parameterized);assert.equal(parameterQuery.parameters[0].name,'minimum');
 const callable=await hover(16);
 const callResponse=await post('/api/compile',{selector:callable,arguments:{options:{fields:['id']}}});assert.equal(callResponse.status,200,await callResponse.clone().text());
 const call=await callResponse.json() as any;assert.equal(call.configuration.signature.kind,'function');assert.deepEqual(call.configuration.arguments.options.fields,['id']);
 const currentCall=await post('/api/explorer/open',{selector:selectorFromUrl(call.url),compact:true,options:{kind:'graph',direction:'out',depth:1}});assert.equal(currentCall.status,200,await currentCall.clone().text());const callDoc=await currentCall.json() as any;assert.notEqual(callDoc.document.kind,'function','reload resolves the current invocation, not the function declaration');assert.equal(call.configuration.signature.typeLabel,callDoc.document.typeLabel,'callable return metadata matches the current invocation');
 const repeatedCall=await compile(selectorFromUrl(call.url));assert.equal(repeatedCall.sql,call.sql,'arguments in the locator URL reproduce the same invocation');
 const unbound=await hover(19);const docResponse=await post('/api/explorer/open',{selector:unbound,compact:true});assert.equal(docResponse.status,200,await docResponse.clone().text());
 assert.equal((await post('/api/compile',{selector:unbound})).status,422,'description does not require compilable SQL');
 const readOnly=await(await post('/api/code/lsp',{operation:'hover',path:'consumer.lua',position:{line:4,character:15}})).json() as any;
 const readLink=selectorFromUrl(readOnly.contents.value.match(/\[Открыть SQL и результат ↗\]\(([^)]+)\)/)[1]);
 assert.ok(readLink.locator && !('provider' in readLink.locator));
 const ignoredText=await(await post('/api/code/lsp',{operation:'hover',path:'consumer.lua',position:{line:4,character:15},source:'return true'})).json() as any;
 assert.equal(ignoredText.contents.value,readOnly.contents.value);
 send('textDocument/didClose',{textDocument:{uri}});
 assert.equal((await compile(first)).sql,a.sql,'closing an editor keeps the saved expression');
 await rpc('shutdown',{});send('exit',{});await once(child,'exit');
 assert.equal((await compile(first)).sql,a.sql,'LSP shutdown preserves the shared saved model');
 await app.close();
 const restarted=await startServer(root);restartClose=restarted.close;
 const response=await fetch(restarted.url+'/api/compile',{method:'POST',headers:{'Content-Type':'application/json','X-TypeQL-Token':restarted.token},body:JSON.stringify({selector:first})});
 assert.equal(response.status,200,await response.clone().text());
 assert.equal((await response.json() as any).sql,a.sql);
 assert.equal(await readFile(file,'utf8'),extra);
 assert.deepEqual(await readdir(join(root,'.typeql/previews')).catch(()=>[]),[]);

});

// A derived reference must keep its generation when compile returns a reload URL.
test('derived locator URLs retain the generation guard',()=>{
 const selector={path:'base.Model',reference:'dimension1',generation:'current-generation'};
 assert.equal(selectorFromUrl(objectAddress(selector)).generation,selector.generation);
});
