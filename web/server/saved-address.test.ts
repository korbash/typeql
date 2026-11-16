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
 assert.throws(()=>objectAddress({saved,locator:{uri:'file:///x.lua',position:{line:0,character:0},anchor:'0000000000000000'}}));
 assert.throws(()=>selectorFromUrl('/c/ff'));
 assert.throws(()=>selectorFromUrl('/e/7b7d'),/временно недоступны/);
});
