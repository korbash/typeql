// Frontend development runner: Node is confined to Angular build/browser tooling.
import {spawnSync} from 'node:child_process';
import {readdirSync,mkdirSync,readFileSync,writeFileSync,rmSync,mkdtempSync} from 'node:fs';
import {resolve,join,dirname} from 'node:path';
import {fileURLToPath,pathToFileURL} from 'node:url';
import './generate-contract.ts';
const web=fileURLToPath(new URL('../',import.meta.url)),sdk=resolve(web,'..');
const extension=process.platform==='win32'?'.exe':'';
const env={...process.env,TYPEQL_LSP_BIN:join(sdk,'app/target/release/typeql-lsp'+extension)};
function run(bin:string,args:string[],extra:Record<string,string>={}){const r=spawnSync(bin,args,{cwd:web,env:{...env,...extra},stdio:'inherit'});if(r.error)throw r.error;if(r.status!==0)throw new Error(`${bin} exited ${r.status}`);}
const consumer=process.argv[2];
if(!consumer){
 run(process.execPath,[join(web,'node_modules/typescript/bin/tsc'),'--noEmit','-p','tsconfig.server.json']);
 run(process.execPath,['--test','--test-concurrency=1',...readdirSync(join(web,'server')).filter(n=>n.endsWith('.test.ts')).map(n=>join(web,'server',n))]);
}else{
 const root=resolve(consumer),tests=join(root,'tests/web');mkdirSync(join(web,'.typeql-tests'),{recursive:true});const stage=mkdtempSync(join(web,'.typeql-tests','consumer-'));
 try{
  for(const kind of ['server','e2e']){mkdirSync(join(stage,kind));for(const name of readdirSync(join(tests,kind))){if(!name.endsWith('.ts'))continue;let source=readFileSync(join(tests,kind,name),'utf8');
   source=source.replace(/from (['"])(\.[^'"]+)\1/g,(all,quote,path)=>{
    const target=resolve(web,kind,path);return `from ${quote}${pathToFileURL(target).href}${quote}`;
   });
   source=source.replace(/import\((['"])(\.[^'"]+)\1\)/g,(all,quote,path)=>`import(${quote}${pathToFileURL(resolve(web,kind,path)).href}${quote})`);
   writeFileSync(join(stage,kind,name),source);
  }}
  if(process.env.TYPEQL_TEST_STAGE!=='e2e') run(process.execPath,['--test','--test-concurrency=1',...(process.env.TYPEQL_TEST_NAME_PATTERN?['--test-name-pattern='+process.env.TYPEQL_TEST_NAME_PATTERN]:[]),...readdirSync(join(stage,'server')).map(n=>join(stage,'server',n))],{TYPEQL_TEST_PROJECT:root,TYPEQL_TEST_PROJECT_URL:pathToFileURL(root+"/").href,TYPEQL_TEST_SDK_URL:pathToFileURL(sdk+"/").href});
  if(process.env.TYPEQL_TEST_STAGE!=='server') run(process.execPath,[join(web,'node_modules/@playwright/test/cli.js'),'test',...process.argv.slice(3)],{TYPEQL_TEST_PROJECT:root,TYPEQL_TEST_PROJECT_URL:pathToFileURL(root+"/").href,TYPEQL_TEST_SDK_URL:pathToFileURL(sdk+"/").href,TYPEQL_TEST_DIR:join(stage,'e2e')});
 }finally{rmSync(stage,{recursive:true,force:true});}
}
