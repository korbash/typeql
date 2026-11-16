import test from 'node:test';
import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';

test('Explorer responses are complete and reconstructible without a view session',{skip:'Step5: legacy registry/rootDocument replay; saved logical reconstruction is covered by saved-explorer tests'},()=>{
  const output=execFileSync(fileURLToPath(new URL('../../app/target/release/typeql-lsp'+(process.platform==='win32'?'.exe':''),import.meta.url)),['--run',fileURLToPath(new URL('./testing/explorer-optimization.lua',import.meta.url))],{cwd:fileURLToPath(new URL('../../',import.meta.url)),encoding:'utf8',timeout:30000,env:{...process.env,TYPEQL_STORE_FILE:':memory:',TYPEQL_SELECTED_LAUNCHER:'test'}});
  const size=JSON.parse(output);assert.equal(size.repeated,size.first,output);
});
