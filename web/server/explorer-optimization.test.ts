import test from 'node:test';
import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';

test('one open describes once and compact views reuse relationship rows and navigation across sessions',()=>{
  const output=execFileSync(fileURLToPath(new URL('../../bin/typeql'+(process.platform==='win32'?'.exe':''),import.meta.url)),['--run',fileURLToPath(new URL('./testing/explorer-optimization.lua',import.meta.url))],{cwd:fileURLToPath(new URL('../../',import.meta.url)),encoding:'utf8',timeout:30000,env:{...process.env,TYPEQL_STORE_FILE:':memory:',TYPEQL_SELECTED_LAUNCHER:'test'}});
  const size=JSON.parse(output);assert.ok(size.repeated<size.first/2,output);
});
