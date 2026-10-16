import test from 'node:test';
import assert from 'node:assert/strict';
import { resolveType, missingTypeNamespaces } from './testing/explorer.ts';
import type { RelationshipNode } from '../shared/relationship-graph.ts';

const item: RelationshipNode = {id:'base.Item',name:'Item',path:'base.Item',aliases:['dimensions.SelectedItems'],declarations:[
  {name:'Item',path:'base.Item',definition:{path:'./lua/sample/base/items.lua',line:2}},
  {name:'SelectedItems',path:'dimensions.SelectedItems',definition:{path:'./lua/sample/semantic/sources/items.lua',line:3}},
]};
test('grouped result names never replace their key types or enable their type declarations',()=>{
  const user:RelationshipNode={id:'Sensor',name:'Sensor',path:'base.Sensor',declarations:[
    {name:'FirstReading',path:'dimensions.FirstReading',typeAlias:false,exports:[{namespace:'summary',name:'FirstReading'}]},
    {name:'Sensor',path:'dimensions.Sensor',typeAlias:true,exports:[{namespace:'core',name:'Sensor'}]},
  ]};
  const nodes=[user,{id:'Actor',name:'SensorOrDevice',path:'base.SensorOrDevice'}];
  for(const order of [['summary','core'],['core','summary']]) {
    const result=resolveType(user,nodes,new Set(),order);
    assert.deepEqual(result.candidates.map(c=>c.name),['Sensor']);
    assert.ok(!result.candidates[0].nameAliases?.some(a=>a.name==='FirstReading'));
  }
  assert.equal(resolveType(user,nodes,new Set(),['summary']).candidates.length,0);
  assert.deepEqual(resolveType(user,nodes,new Set()).candidates.map(c=>c.name),['Sensor']);
  // The result itself remains navigable in the declaration catalogue.
  assert.equal(resolveType(user,nodes,new Set(),['summary'],true).candidates[0].path,'dimensions.FirstReading');
  assert.deepEqual(missingTypeNamespaces(nodes,[{id:'subtype',source:'Sensor',target:'Actor',name:'⊆',file:'model.lua'}],['summary'],['summary','core']),['core']);
});
test('type resolution uses the enabled declaration files, keeps equal aliases and never defaults to a disabled base',()=>{
  const enabled=resolveType(item,[item],new Set(['lua/sample/base/items.lua']));
  assert.deepEqual(enabled.candidates.map(c=>c.path),['dimensions.SelectedItems']);
  assert.equal(enabled.conflict,false);
  const both=resolveType(item,[item],new Set());
  assert.deepEqual(both.candidates.map(c=>c.path),['base.Item','dimensions.SelectedItems']);
  assert.equal(both.conflict,false);
  assert.equal(resolveType(item,[item],new Set(item.declarations!.map(d=>d.definition!.path.replace('./','')))).candidates.length,0);
  assert.deepEqual(resolveType({name:'SelectedItems',path:'dimensions.SelectedItems'},[item],new Set()).candidates,both.candidates);
});
test('different semantic types with the same name conflict only among enabled files',()=>{
  const other: RelationshipNode={id:'other',path:'other.Item',name:'Item',definition:{path:'lua/sample/other.lua',line:1}};
  assert.equal(resolveType(item,[item,other],new Set()).conflict,true);
  assert.equal(resolveType(item,[item,other],new Set(['lua/sample/other.lua'])).conflict,false);
  assert.equal(resolveType({name:'Item',reference:'frozen'},[item,other],new Set()).known,false);
  assert.equal(resolveType({name:'Item',path:'metrics.Item'},[item,other],new Set()).known,false);
});
test('all aliases of an ambiguous type resolve to the same declaration choices',()=>{
  const table:RelationshipNode={id:'table',path:'tables.SelectedItems',name:'SelectedItems',definition:{path:'lua/sample/tables/init.lua',line:1}};
  const expected=['base.Item','dimensions.SelectedItems','tables.SelectedItems'];
  for(const link of [item,{name:'SelectedItems',path:'dimensions.SelectedItems'},table]) {
    const result=resolveType(link,[item,table],new Set());
    assert.equal(result.conflict,true);
    assert.deepEqual(result.candidates.map(c=>c.path),expected);
  }
  assert.equal(resolveType(item,[item,table],new Set(['lua/sample/tables/init.lua'])).conflict,false);
});


test('hidden inclusion endpoints choose namespaces covering the missing types, not every alias',()=>{
  const declaration=(name:string,namespace:string)=>({name,path:namespace+'.'+name,exports:[{name,namespace}]});
  const nodes:RelationshipNode[]=[
    {id:'Items',...declaration('Items','combined')},
    {id:'Primary',name:'Primary',path:'raw.Primary',declarations:[declaration('Primary','raw'),declaration('Primary','primary')]},
    {id:'Secondary',name:'Secondary',path:'raw.Secondary',declarations:[declaration('Secondary','raw'),declaration('Secondary','secondary')]},
    {id:'String',name:'String',path:'types.String'},
  ];
  const edges=['Primary','Secondary'].map(source=>({id:source,source,target:'Items',name:'⊆',file:'items.lua'}));
  assert.deepEqual(missingTypeNamespaces(nodes,edges,['combined'],['combined','raw','primary','secondary']),['raw']);
  assert.deepEqual(missingTypeNamespaces(nodes,edges,['combined','raw'],['combined','raw','primary','secondary']),[]);
  assert.deepEqual(missingTypeNamespaces(nodes,edges,['combined','primary'],['combined','raw','primary','secondary']),['raw']);
  assert.deepEqual(missingTypeNamespaces(nodes,edges,[],['combined','raw','primary','secondary']),['raw','combined']);
  assert.deepEqual(missingTypeNamespaces(nodes,[{id:'s',source:'Items',target:'String',name:'⊆',file:'types.lua'}],['combined'],['combined','raw']),[]);
});
