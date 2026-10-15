import test from 'node:test';
import assert from 'node:assert/strict';
import { resolveType, missingTypeNamespaces } from './testing/explorer.ts';
import type { RelationshipNode } from '../shared/relationship-graph.ts';

const lite: RelationshipNode = {id:'base.LiteDeal',name:'LiteDeal',path:'base.LiteDeal',aliases:['dimensions.LiteDeals'],declarations:[
  {name:'LiteDeal',path:'base.LiteDeal',definition:{path:'./lua/sample/base/deals.lua',line:157}},
  {name:'LiteDeals',path:'dimensions.LiteDeals',definition:{path:'./lua/sample/semantic/sources/deals.lua',line:114}},
]};
test('grouped result names never replace their key types or enable their type declarations',()=>{
  const user:RelationshipNode={id:'User',name:'User',path:'base.User',declarations:[
    {name:'FirstPromo',path:'dimensions.FirstPromo',typeAlias:false,exports:[{namespace:'audience',name:'FirstPromo'}]},
    {name:'User',path:'dimensions.User',typeAlias:true,exports:[{namespace:'core',name:'User'}]},
  ]};
  const nodes=[user,{id:'Actor',name:'UserOrBot',path:'base.UserOrBot'}];
  for(const order of [['audience','core'],['core','audience']]) {
    const result=resolveType(user,nodes,new Set(),order);
    assert.deepEqual(result.candidates.map(c=>c.name),['User']);
    assert.ok(!result.candidates[0].nameAliases?.some(a=>a.name==='FirstPromo'));
  }
  assert.equal(resolveType(user,nodes,new Set(),['audience']).candidates.length,0);
  assert.deepEqual(resolveType(user,nodes,new Set()).candidates.map(c=>c.name),['User']);
  // The result itself remains navigable in the declaration catalogue.
  assert.equal(resolveType(user,nodes,new Set(),['audience'],true).candidates[0].path,'dimensions.FirstPromo');
  assert.deepEqual(missingTypeNamespaces(nodes,[{id:'subtype',source:'User',target:'Actor',name:'⊆',file:'model.lua'}],['audience'],['audience','core']),['core']);
});
test('type resolution uses the enabled declaration files, keeps equal aliases and never defaults to a disabled base',()=>{
  const enabled=resolveType(lite,[lite],new Set(['lua/sample/base/deals.lua']));
  assert.deepEqual(enabled.candidates.map(c=>c.path),['dimensions.LiteDeals']);
  assert.equal(enabled.conflict,false);
  const both=resolveType(lite,[lite],new Set());
  assert.deepEqual(both.candidates.map(c=>c.path),['base.LiteDeal','dimensions.LiteDeals']);
  assert.equal(both.conflict,false);
  assert.equal(resolveType(lite,[lite],new Set(lite.declarations!.map(d=>d.definition!.path.replace('./','')))).candidates.length,0);
  assert.deepEqual(resolveType({name:'LiteDeals',path:'dimensions.LiteDeals'},[lite],new Set()).candidates,both.candidates);
});
test('different semantic types with the same name conflict only among enabled files',()=>{
  const other: RelationshipNode={id:'other',path:'other.LiteDeal',name:'LiteDeal',definition:{path:'lua/sample/other.lua',line:1}};
  assert.equal(resolveType(lite,[lite,other],new Set()).conflict,true);
  assert.equal(resolveType(lite,[lite,other],new Set(['lua/sample/other.lua'])).conflict,false);
  assert.equal(resolveType({name:'LiteDeal',reference:'frozen'},[lite,other],new Set()).known,false);
  assert.equal(resolveType({name:'LiteDeal',path:'metrics.LiteDeal'},[lite,other],new Set()).known,false);
});
test('all aliases of an ambiguous type resolve to the same declaration choices',()=>{
  const table:RelationshipNode={id:'table',path:'tables.LiteDeals',name:'LiteDeals',definition:{path:'lua/sample/tables/init.lua',line:1}};
  const expected=['base.LiteDeal','dimensions.LiteDeals','tables.LiteDeals'];
  for(const link of [lite,{name:'LiteDeals',path:'dimensions.LiteDeals'},table]) {
    const result=resolveType(link,[lite,table],new Set());
    assert.equal(result.conflict,true);
    assert.deepEqual(result.candidates.map(c=>c.path),expected);
  }
  assert.equal(resolveType(lite,[lite,table],new Set(['lua/sample/tables/init.lua'])).conflict,false);
});


test('hidden inclusion endpoints choose namespaces covering the missing types, not every alias',()=>{
  const declaration=(name:string,namespace:string)=>({name,path:namespace+'.'+name,exports:[{name,namespace}]});
  const nodes:RelationshipNode[]=[
    {id:'Deals',...declaration('Deals','income')},
    {id:'Adopt',name:'Adopt',path:'raw.Adopt',declarations:[declaration('Adopt','raw'),declaration('Adopt','cv')]},
    {id:'Lite',name:'Lite',path:'raw.Lite',declarations:[declaration('Lite','raw'),declaration('Lite','lite')]},
    {id:'String',name:'String',path:'types.String'},
  ];
  const edges=['Adopt','Lite'].map(source=>({id:source,source,target:'Deals',name:'⊆',file:'deals.lua'}));
  assert.deepEqual(missingTypeNamespaces(nodes,edges,['income'],['income','raw','cv','lite']),['raw']);
  assert.deepEqual(missingTypeNamespaces(nodes,edges,['income','raw'],['income','raw','cv','lite']),[]);
  assert.deepEqual(missingTypeNamespaces(nodes,edges,['income','cv'],['income','raw','cv','lite']),['raw']);
  assert.deepEqual(missingTypeNamespaces(nodes,edges,[],['income','raw','cv','lite']),['raw','income']);
  assert.deepEqual(missingTypeNamespaces(nodes,[{id:'s',source:'Deals',target:'String',name:'⊆',file:'types.lua'}],['income'],['income','raw']),[]);
});
