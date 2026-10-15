// Development harness: the browser talks to the actual Rust HTTP server.
import { spawn } from 'node:child_process';
import { mkdtemp, rm, mkdir, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
const sdk=fileURLToPath(new URL('../../',import.meta.url));
const root=process.env.TYPEQL_TEST_PROJECT || sdk;
const directory=await mkdtemp(join(tmpdir(),'typeql-browser-test-'));
await mkdir(join(root,'.typeql'),{recursive:true});
const marker=join(root,'.typeql/browser-test-'+(process.env.TYPEQL_E2E_PORT || '4311')+'.json');
await writeFile(marker,JSON.stringify({directory}),{mode:0o600});
const legacy=process.env.TYPEQL_TEST_LEGACY_HTTP==='1';
const child=spawn(legacy?process.execPath:join(sdk,'lsp/target/debug/examples/explorer_fixture'+(process.platform==='win32'?'.exe':'')),legacy?[join(sdk,'web/server/testing/legacy/browser-server.ts')]:[],{
  cwd:root,env:{...process.env,PATH:process.env.TYPEQL_NO_NODE_PATH || process.env.PATH,TYPEQL_ROOT:root,TYPEQL_LIBRARY_ROOT:sdk,TYPEQL_PREVIEW_DIR:directory,PORT:process.env.TYPEQL_E2E_PORT || '4311'},stdio:'inherit',
});
child.on('error',error=>{console.error(error);process.exitCode=1;});
child.on('exit',code=>{process.exitCode=code || 0;});
process.on('SIGTERM',async()=>{child.kill('SIGTERM');await rm(directory,{recursive:true,force:true});await rm(marker,{force:true});});
