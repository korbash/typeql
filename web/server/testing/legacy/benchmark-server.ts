// Development-only baseline for measuring the retired Node → LSP transport.
import { createApp } from './app.ts';
import { CodeWorkspace } from './code.ts';
import { settings } from './settings.ts';
import { fileURLToPath } from 'node:url';
const root=fileURLToPath(new URL('../../../../',import.meta.url));
const config=settings(root);
const explore=CodeWorkspace.prototype.explore;
CodeWorkspace.prototype.explore=function(args,signal){
  const started=performance.now();const result=explore.call(this,args,signal);
  if(args[0]==='--warmup')void result.then(()=>console.error('typeql-web: warmup ready '+Math.round(performance.now()-started)+'ms'));
  return result;
};
const app=createApp({...config,backend:{databases:async()=>[],execute:async()=>{throw Error('benchmark does not execute SQL');}}});
app.listen(config.port,'127.0.0.1');
process.on('SIGTERM',()=>{app.close();app.closeAllConnections();});
