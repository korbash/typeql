import test from 'node:test';
import assert from 'node:assert/strict';
import {selectorFromUrl,objectAddress} from '../shared/address.ts';
test('saved Cell and exact Name roundtrip independently of source position',()=>{
 const saved={cell:'ab'.repeat(32),namespace:'file:reports/users',name:'платёж'};
 const url=objectAddress({saved});
 assert.ok(url.startsWith('/c/'));
 assert.deepEqual(selectorFromUrl(url).saved,saved);
 assert.notEqual(objectAddress({saved:{...saved,name:'second'}}),url);
 for(const bad of [{...saved,cell:'12'},{...saved,name:''},{...saved,namespace:'@internal'},{...saved,extra:'x'}])assert.throws(()=>objectAddress({saved:bad}));
 assert.throws(()=>objectAddress({saved,path:'other'}));
 assert.throws(()=>selectorFromUrl('/c/ff'));
});
test('same-name metric links preserve distinct declaration domains',()=>{
 const base={cell:'ab'.repeat(32),namespace:'sample',name:'score'};
 const addresses=['left','right'].map(domain=>{
  const saved={...base,domain};
  const url=objectAddress({saved});
  assert.deepEqual(selectorFromUrl(url).saved,saved);
  return url;
 });
 assert.notEqual(addresses[0],addresses[1]);
 assert.notEqual(addresses[0],objectAddress({saved:base}));
 for(const domain of ['', 'a\0b', 'x'.repeat(4097)])assert.throws(()=>objectAddress({saved:{...base,domain}}));
});
test('a /m/ address names the current publication by namespace path',()=>{
 for(const path of ['deals.Deal','reports.daily.Deal','file:reports/users.Deal']){
  const url=objectAddress({path});
  assert.ok(url.startsWith('/m/'));
  const selector=selectorFromUrl(url+'?inspect=1');
  assert.equal(selector.path,path);
  assert.equal(selector.saved,undefined);
 }
});
