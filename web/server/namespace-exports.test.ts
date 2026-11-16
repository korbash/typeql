import test from 'node:test';
import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';

test('explicit namespace exports are visible and ordinary Lua metrics introduce no names',()=>{
 const result=execFileSync(fileURLToPath(new URL('../../app/target/release/typeql-lsp'+(process.platform==='win32'?'.exe':''),import.meta.url)),['--run',fileURLToPath(new URL('./testing/namespace-exports.lua',import.meta.url))],{cwd:fileURLToPath(new URL('../../',import.meta.url)),encoding:'utf8',timeout:30000,env:{...process.env,TYPEQL_STORE_FILE:':memory:',TYPEQL_SELECTED_LAUNCHER:'test'}});
 assert.equal(result.trim(),'ok');
});
