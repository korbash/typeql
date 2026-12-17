import test from 'node:test';
import assert from 'node:assert/strict';
const token='ab'.repeat(32);
const page=globalThis as any;
page.window={location:{hash:'',pathname:'/c/x',search:'?inspect=1'}};
page.history={state:null,replaceState:(_state:unknown,_title:string,url:string)=>{page.window.location.hash='';page.replaced=url;}};
// A browser that blocks tab storage (Brave shields) throws on every access.
page.sessionStorage={setItem(){throw new Error('blocked');},getItem(){throw new Error('blocked');}};
const sent:Headers[]=[];
page.fetch=async(_url:string,init:RequestInit)=>{sent.push(new Headers(init.headers));return new Response('{"ok":true}');};
const {captureAccess,apiRequest,accessMessages}=await import('../src/app/access.ts');
test('without a key no request is sent',async()=>{
 await assert.rejects(apiRequest('/session'),{message:accessMessages.token_missing});
 assert.equal(sent.length,0);
});
test('the launch key reaches the API header when tab storage is blocked',async()=>{
 page.window.location.hash='#typeql-token='+token;
 assert.equal(captureAccess(),token);
 assert.equal(page.replaced,'/c/x?inspect=1');
 await apiRequest('/session');
 assert.equal(sent.at(-1)?.get('X-TypeQL-Token'),token);
});
test('the server reason selects the explanation of a rejected key',async()=>{
 page.fetch=async()=>new Response('{"error":"x","reason":"token_stale"}',{status:403});
 await assert.rejects(apiRequest('/session'),{message:accessMessages.token_stale});
});
