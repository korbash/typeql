import {randomBytes} from 'node:crypto';
// Development harness: the browser talks to the actual Rust HTTP server.
import { spawn,spawnSync } from 'node:child_process';
import { mkdtemp, rm, mkdir, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
const sdk=fileURLToPath(new URL('../../',import.meta.url));
const root=process.env.TYPEQL_TEST_PROJECT || sdk;
const directory=await mkdtemp(join(tmpdir(),'typeql-browser-test-'));
await mkdir(join(root,'.typeql'),{recursive:true});
const marker=join(root,'.typeql/browser-test-'+(process.env.TYPEQL_E2E_PORT || '4311')+'.json');
const token=randomBytes(32).toString('hex');
await writeFile(marker,JSON.stringify({directory,token}),{mode:0o600});
const child=spawn(join(sdk,'app/target/debug/examples/explorer_fixture'+(process.platform==='win32'?'.exe':'')),[],{
  cwd:root,env:{...process.env,PATH:process.env.TYPEQL_NO_NODE_PATH || process.env.PATH,TYPEQL_ROOT:root,TYPEQL_LIBRARY_ROOT:sdk,TYPEQL_PREVIEW_DIR:directory,TYPEQL_HTTP_ACCESS_TOKEN:token,PORT:process.env.TYPEQL_E2E_PORT || '4311'},stdio:'inherit',
});
child.on('error',error=>{console.error(error);process.exitCode=1;});
child.on('exit',code=>{process.exitCode=code || 0;});
process.on('SIGTERM',async()=>{child.kill('SIGTERM');spawnSync(process.env.TYPEQL_LSP_BIN || join(sdk,'app/target/release/typeql-lsp'+(process.platform==='win32'?'.exe':'')),['owner','stop'],{cwd:root,env:{...process.env,TYPEQL_ROOT:root,TYPEQL_SELECTED_LAUNCHER:'test'},timeout:8000,stdio:'ignore'});await rm(directory,{recursive:true,force:true});await rm(marker,{force:true});});
