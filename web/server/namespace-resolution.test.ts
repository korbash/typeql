import test from 'node:test';
import assert from 'node:assert/strict';
import {namespaceNames,namespaceHint} from './testing/explorer.ts';
import {resolveType} from './testing/explorer.ts';
import type {InspectionLink} from '../shared/inspection.ts';

test('namespace order selects formula aliases, hover preserves other names, conflicts are qualified',()=>{
  const metric=(namespace:string,name:string,semanticId:string):InspectionLink=>({name,path:namespace+'.'+name,semanticId,exports:[{namespace,name,path:namespace+'.'+name}]});
  const items=[metric('sales','revenue','x'),metric('finance','income','x'),metric('legacy','income','y')];
  const selected=namespaceNames(items,['finance','sales','legacy']);
  assert.deepEqual(selected.map(m=>m.displayName),['finance.income','legacy.income']);
  assert.equal(namespaceHint(selected[0]),'finance.income\nsales.revenue');
  assert.deepEqual(namespaceNames(items,['sales','finance','legacy']).map(m=>m.displayName),['revenue','income']);
  assert.deepEqual(namespaceNames(items,[]),[]);
  assert.equal(items[0].displayName,undefined);
});
test('identical formulas on different sources stay separate',()=>{
  const items=[{id:'a',source:'A',name:'total',semanticId:'sum(amount)',exports:[{namespace:'x',name:'total'}]},
    {id:'b',source:'B',name:'total',semanticId:'sum(amount)',exports:[{namespace:'y',name:'total'}]}];
  assert.equal(namespaceNames(items,['x','y'],item=>item.source+item.semanticId).length,2);
});
test('aliases retain each export path and same-namespace formula conflicts remain distinguishable',()=>{
  const metric=(owner:string,semanticId:string)=>({name:'price',semanticId,exports:[{namespace:'commerce',name:'price',path:`namespaces.commerce.${owner}.price`}]});
  const same=namespaceNames([metric('Deals','same'),metric('Purchases','same')],['commerce']);
  assert.equal(same.length,1);
  assert.equal(same[0].displayName,'price');
  assert.equal(namespaceHint(same[0]),'commerce.Deals.price\ncommerce.Purchases.price');
  const different=namespaceNames([metric('Deals','one'),metric('Purchases','two')],['commerce']);
  assert.deepEqual(different.map(m=>m.displayName),['commerce.Deals.price','commerce.Purchases.price']);
});
test('type aliases resolve by namespace order and duplicate names get namespace prefixes',()=>{
  const nodes=[{id:'one',path:'base.One',name:'One',declarations:[
    {name:'One',path:'base.One',exports:[{namespace:'raw',name:'Deal'}]},
    {name:'Renamed',path:'model.Renamed',exports:[{namespace:'commerce',name:'Trade'}]},
  ]},{id:'two',path:'base.Two',name:'Two',exports:[{namespace:'other',name:'Deal'}]}];
  const result=resolveType(nodes[0],nodes,new Set(),['raw','other','commerce']);
  assert.deepEqual(result.candidates.map(c=>c.name),['raw.Deal']);
  const reordered=resolveType(nodes[0],nodes,new Set(),['commerce','raw','other']);
  assert.deepEqual(reordered.candidates.map(c=>c.name),['Trade']);
  assert.equal(reordered.candidates[0].nameAliases?.length,2);
  assert.deepEqual(resolveType(nodes[1],nodes,new Set(),['raw','other','commerce']).candidates.map(c=>c.name),['other.Deal']);
});

test('metric name conflicts are scoped to their source dimension',()=>{
  const items=[{name:'id',source:'A',semanticId:'one',exports:[{namespace:'raw',name:'id'}]},
    {name:'id',source:'B',semanticId:'two',exports:[{namespace:'raw',name:'id'}]}];
  assert.deepEqual(namespaceNames(items,['raw'],m=>m.semanticId,m=>m.source).map(m=>m.displayName),['id','id']);
});
