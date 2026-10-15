import test from 'node:test';
import assert from 'node:assert/strict';
import {cp,mkdir,mkdtemp,readFile,writeFile,rm,readdir} from 'node:fs/promises';
import {join} from 'node:path';
import {tmpdir} from 'node:os';
import {fileURLToPath,pathToFileURL} from 'node:url';
import {once} from 'node:events';
import {spawn} from 'node:child_process';
import {createApp} from './testing/legacy/app.ts';
import {selectorFromUrl,objectAddress} from '../shared/address.ts';

test('live locators distinguish equal local names, reload overlays, invalidate generations and never create snapshots',{timeout:60000},async t=>{
 const repository=fileURLToPath(new URL('../../',import.meta.url)),root=await mkdtemp(join(tmpdir(),'typeql-locator-'));
 await mkdir(join(root,'lua/sample'),{recursive:true});await mkdir(join(root,'scripts'));await mkdir(join(root,'lsp/target/release'),{recursive:true});
 await writeFile(join(root,'typeql.json'),JSON.stringify({entrypoint:'sample.project'}));
  await cp(join(repository,'lua/typeql'),join(root,'lua/typeql'),{recursive:true});
 await cp(join(repository,'scripts/typeql-lsp-worker.lua'),join(root,'scripts/typeql-lsp-worker.lua'));
 await cp(join(repository,'lsp/target/release/typeql-lsp'),join(root,'lsp/target/release/typeql-lsp'));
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
 const executed:any[]=[];
 const app=createApp({root,staticDir:root,backend:{databases:async()=>[{id:'test',name:'test',engine:'snowflake'}],execute:async(...args)=>{executed.push(args);return {columns:[],rows:[],rowCount:0,truncated:false,database:'test',executedSql:args[1].sql,elapsedMs:0};}}});
 app.listen(0,'127.0.0.1');await once(app,'listening');
 const base=`http://127.0.0.1:${(app.address() as any).port}`,{token}=await(await fetch(base+'/api/session')).json() as any;
 const child=spawn(join(root,'lsp/target/release/typeql-lsp'),['--stdio'],{cwd:root,env:{...process.env,TYPEQL_ROOT:root,TYPEQL_EXPLORER_AUTOSTART:'0',TYPEQL_EXPLORER_URL:base},stdio:['pipe','pipe','pipe']});
 t.after(async()=>{child.kill();if(app.listening){app.close();app.closeAllConnections();await once(app,'close');}await rm(root,{recursive:true,force:true});});
 let bytes=Buffer.alloc(0),seq=0;const pending=new Map<number,(v:any)=>void>();
 child.stdout.on('data',chunk=>{bytes=Buffer.concat([bytes,chunk]);while(true){const end=bytes.indexOf('\r\n\r\n');if(end<0)break;const length=Number(bytes.subarray(0,end).toString().match(/Content-Length: (\d+)/i)?.[1]);if(bytes.length<end+4+length)break;const message=JSON.parse(bytes.subarray(end+4,end+4+length).toString());bytes=bytes.subarray(end+4+length);pending.get(message.id)?.(message);pending.delete(message.id);}});
 const send=(method:string,params:any,id?:number)=>{const body=JSON.stringify({jsonrpc:'2.0',method,params,...(id?{id}:{})});child.stdin.write(`Content-Length: ${Buffer.byteLength(body)}\r\n\r\n${body}`);};
 const rpc=(method:string,params:any)=>new Promise<any>(resolve=>{const id=++seq;pending.set(id,resolve);send(method,params,id);});
 const post=(path:string,body:any)=>fetch(base+path,{method:'POST',headers:{'Content-Type':'application/json','X-TypeQL-Token':token},body:JSON.stringify(body)});
 const hover=async(line:number)=>{const r=await rpc('textDocument/hover',{textDocument:{uri},position:{line,character:15}});assert.ok(r.result?.contents?.value,JSON.stringify(r));return selectorFromUrl(r.result.contents.value.match(/\[Открыть SQL и результат ↗\]\(([^)]+)\)/)[1]);};
 await rpc('initialize',{});send('textDocument/didOpen',{textDocument:{uri,text:source,version:1}});
 const warm=await(await fetch(base+'/api/explorer/resource')).json() as any;
 const first=await hover(4),second=await hover(9);
 assert.notDeepEqual(first.locator,second.locator);
 const compile=async(selector:any)=>{const response=await post('/api/compile',{selector});assert.equal(response.status,200,await response.clone().text());return response.json() as any;};
 const a=await compile(first),b=await compile(second);assert.notEqual(a.sql,b.sql);
 assert.ok(!a.sql.includes('"value"'),'first local selection must not include the second selection');assert.ok(b.sql.includes('"value"'));
 const openedResponse=await post('/api/explorer/open',{selector:first,compact:true,documentUrl:'/e/live?inspect=1',options:{kind:'graph',direction:'out',depth:1}});
 assert.equal(openedResponse.status,200,await openedResponse.clone().text());const opened=await openedResponse.json() as any;
 assert.equal(opened.document.sourceFiles,undefined);assert.equal(opened.version,warm.version,'unchanged consumer must reuse the warmed workspace generation');
 for(const kind of ['types','graph']){const view=await post('/api/explorer/view',{session:opened.session,version:opened.version,compact:true,options:{kind,direction:'both',depth:1}});assert.equal(view.status,200,await view.clone().text());assert.equal((await view.json() as any).reset,undefined);}
 // The current buffer bridge remains readable while Lua evaluates a request.
 const slow="os.execute('sleep 1')\n"+source;send('textDocument/didChange',{textDocument:{uri,version:2},contentChanges:[{text:slow}]});
 const busy=rpc('textDocument/hover',{textDocument:{uri},position:{line:5,character:15}});await new Promise(resolve=>setTimeout(resolve,100));
 const liveDuringEvaluation=await(await fetch(first.locator!.provider!,{signal:AbortSignal.timeout(500)})).json() as any;assert.equal(liveDuringEvaluation.buffers.find((b:any)=>b.uri===uri).source,slow);await busy;
 send('textDocument/didChange',{textDocument:{uri,version:3},contentChanges:[{text:source}]});await rpc('textDocument/completion',{textDocument:{uri},position:{line:4,character:15}});
 const changed=source.replace("{'id'}","{'value'}");send('textDocument/didChange',{textDocument:{uri,version:2},contentChanges:[{text:changed}]});await rpc('textDocument/completion',{textDocument:{uri},position:{line:4,character:15}});
 const updated=await compile(first);assert.notEqual(updated.sql,a.sql);assert.notEqual(updated.generation,a.generation);
 const code=await(await fetch(base+'/api/code/file?'+new URLSearchParams({path:'consumer.lua',context:Buffer.from(JSON.stringify(first.locator)).toString('hex')}))).json() as any;
 assert.equal(code.source,changed);
 assert.equal((await post('/api/execute',{selector:first,generation:a.generation,parameters:{}})).status,409);
 assert.equal((await post('/api/execute',{selector:first,generation:updated.generation,parameters:{},database:'test'})).status,200);assert.equal(executed.length,1);
 send('textDocument/didChange',{textDocument:{uri,version:3},contentChanges:[{text:changed.replace(' local result=selected\n','\n')}]});await rpc('textDocument/completion',{textDocument:{uri},position:{line:4,character:0}});
 assert.equal((await post('/api/compile',{selector:first})).status,422,'deleted expression cannot resolve to second equally named local');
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
 send('textDocument/didChange',{textDocument:{uri,version:4},contentChanges:[{text:extra}]});
 const parameterized=await hover(13);const parameterQuery=await compile(parameterized);assert.equal(parameterQuery.parameters[0].name,'minimum');
 const callable=await hover(16);
 const callResponse=await post('/api/compile',{selector:callable,arguments:{options:{fields:['id']}}});assert.equal(callResponse.status,200,await callResponse.clone().text());
 const call=await callResponse.json() as any;assert.equal(call.configuration.signature.kind,'function');assert.deepEqual(call.configuration.arguments.options.fields,['id']);
 const currentCall=await post('/api/explorer/open',{selector:selectorFromUrl(call.url),compact:true,options:{kind:'graph',direction:'out',depth:1}});assert.equal(currentCall.status,200,await currentCall.clone().text());const callDoc=await currentCall.json() as any;assert.notEqual(callDoc.document.kind,'function','reload resolves the current invocation, not the function declaration');assert.equal(call.configuration.signature.typeLabel,callDoc.document.typeLabel,'callable return metadata matches the current invocation');
 const repeatedCall=await compile(selectorFromUrl(call.url));assert.equal(repeatedCall.sql,call.sql,'arguments in the locator URL reproduce the same invocation');
 const unbound=await hover(19);const docResponse=await post('/api/explorer/open',{selector:unbound,compact:true});assert.equal(docResponse.status,200,await docResponse.clone().text());
 assert.equal((await post('/api/compile',{selector:unbound})).status,422,'description does not require compilable SQL');
 const readOnly=await(await post('/api/code/lsp',{operation:'hover',path:'consumer.lua',position:{line:4,character:15},locator:first.locator})).json() as any;
 const readLink=selectorFromUrl(readOnly.contents.value.match(/\[Открыть SQL и результат ↗\]\(([^)]+)\)/)[1]);assert.equal(readLink.locator?.provider,first.locator?.provider,'read-only code keeps the external editor owner');
 const draftHover=await(await post('/api/code/lsp',{operation:'hover',path:'consumer.lua',position:{line:4,character:15},source:changed,locator:first.locator})).json() as any;
 const draftLink=selectorFromUrl(draftHover.contents.value.match(/\[Открыть SQL и результат ↗\]\(([^)]+)\)/)[1]);assert.ok(draftLink.locator?.provider);assert.notEqual(draftLink.locator?.provider,first.locator?.provider,'an explicitly edited web draft has its own active LSP context');assert.equal((await compile(draftLink)).sql,updated.sql);
 send('textDocument/didClose',{textDocument:{uri}});await rpc('textDocument/completion',{textDocument:{uri},position:{line:0,character:0}});
 assert.equal((await compile(first)).sql,a.sql,'closing buffer returns to the actual saved expression');
 await rpc('shutdown',{});send('exit',{});await once(child,'exit');
 assert.equal((await post('/api/compile',{selector:first})).status,409,'closed context never silently falls back');
 app.close();app.closeAllConnections();await once(app,'close');
 const restarted=createApp({root,staticDir:root,backend:{databases:async()=>[],execute:async()=>{throw Error('SQL must not run');}}});restarted.listen(0,'127.0.0.1');await once(restarted,'listening');t.after(async()=>{restarted.close();restarted.closeAllConnections();await once(restarted,'close');});
 const restartBase=`http://127.0.0.1:${(restarted.address() as any).port}`,restartSession=await(await fetch(restartBase+'/api/session')).json() as any;
 const staleDraft=await fetch(restartBase+'/api/compile',{method:'POST',headers:{'Content-Type':'application/json','X-TypeQL-Token':restartSession.token},body:JSON.stringify({selector:draftLink})});assert.equal(staleDraft.status,409,'a web LSP restart cannot silently fall back from its draft to saved SQL');
 assert.equal(await readFile(file,'utf8'),source);
 assert.deepEqual(await readdir(join(root,'.typeql/previews')).catch(()=>[]),[]);
});

// A derived reference must keep its generation when compile returns a reload URL.
test('derived locator URLs retain the generation guard',()=>{
 const selector={path:'base.Model',reference:'dimension1',generation:'current-generation'};
 assert.equal(selectorFromUrl(objectAddress(selector)).generation,selector.generation);
});
