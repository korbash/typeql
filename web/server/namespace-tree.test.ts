import test from 'node:test';
import assert from 'node:assert/strict';
import {namespaceTree,namespaceVisibility,groupNamespacesByLayer} from './testing/explorer.ts';
import type {NamespaceCatalog} from '../shared/inspection.ts';

test('internal imports do not enable dependency exports in the explorer',()=>{
  const namespaces:NamespaceCatalog[]=[
    {name:'income',imports:['core'],exports:[{name:'income',kind:'metric',semanticId:'income'}]},
    {name:'core',exports:[{name:'price',kind:'metric',semanticId:'price'}]},
  ];
  const income=namespaceVisibility(namespaces,['income']);
  assert.deepEqual([...income.visible.metrics],['income']);
  assert.equal(income.counts.get('core')?.hiddenMetricCount,1);
  const tree=namespaceTree(namespaces[0],'',income.visible,new Set(['income']));
  assert.equal(tree[0].graphMetricCount,1);
  assert.equal(tree[0].hiddenMetricCount,0);
  assert.equal(namespaceVisibility(namespaces,['income','core']).counts.get('core')?.hiddenMetricCount,0);
});

test('namespace tree groups dimensions and functions together by domain and counts formula aliases once',()=>{
  const ns:NamespaceCatalog={name:'income',exports:[
    {name:'Deals',path:'namespaces.income.Deals',kind:'dimension',definition:{path:'lua/sample/base/deals.lua',line:2},
      exportDefinition:{path:'lua/sample/semantic/finance/deal_income.lua',line:110},metrics:[
        {name:'cost',path:'namespaces.income.Deals.cost',semanticId:'formula-one'},
        {name:'expense',path:'namespaces.income.Deals.expense',semanticId:'formula-one'}]},
    {name:'report',path:'namespaces.income.report',semanticId:'function-one',kind:'function',definition:{path:'lua/sample/semantic/finance/aggregates.lua',line:10}},
    {name:'report_alias',path:'namespaces.income.report_alias',semanticId:'function-one',kind:'function',definition:{path:'lua/sample/semantic/finance/aggregates.lua',line:10}},
  ]};
  const tree=namespaceTree(ns);
  assert.deepEqual(tree.map(n=>n.name),['finance']);
  assert.equal(tree[0].children.length,2);
  assert.equal(tree[0].metricCount,1);assert.equal(tree[0].functionCount,1);
  assert.equal(tree[0].children[1].source,'lua/sample/semantic/finance/deal_income.lua');
  assert.equal(tree[0].children[1].children[0].entry?.path,'namespaces.income.Deals');
  const filtered=namespaceTree(ns,'expense');
  assert.equal(filtered.length,1);
  assert.deepEqual(filtered[0].children[0].children[0].children.map(n=>n.name),['expense']);
  assert.equal(namespaceTree(ns,'no-such-metric').length,0);
  assert.equal(ns.exports.length,3);
});


test('hidden counts measure additions to enabled namespaces, including aliases across files',()=>{
  const metric=(namespace:string,name:string,semanticId:string,file:string)=>({
    name,path:'namespaces.'+namespace+'.'+name,kind:'metric' as const,semanticId,
    definition:{path:'lua/sample/semantic/finance/'+file+'.lua',line:1},
    metrics:[{name,path:'namespaces.'+namespace+'.'+name,semanticId}],
  });
  const namespaces:NamespaceCatalog[]=[
    {name:'sales',exports:[metric('sales','amount','shared','first'),
      {name:'report',kind:'function',semanticId:'report'}]},
    {name:'finance',exports:[metric('finance','income','shared','first'),
      metric('finance','amount','different','first'),metric('finance','cost_alias','different','second'),
      {name:'report_alias',kind:'function',semanticId:'report'},
      {name:'own_report',kind:'function',semanticId:'own-report'}]},
  ];
  const none=namespaceVisibility(namespaces,[]);
  assert.equal(none.counts.get('finance')?.hiddenMetricCount,2);
  const sales=namespaceVisibility(namespaces,['sales']);
  assert.deepEqual(sales.counts.get('sales'),{metricCount:1,hiddenMetricCount:0,functionCount:1,hiddenFunctionCount:0});
  assert.deepEqual(sales.counts.get('finance'),{metricCount:2,hiddenMetricCount:1,functionCount:2,hiddenFunctionCount:1});
  const tree=namespaceTree(namespaces[1],'',sales.visible);
  const folder=tree.find(n=>n.name==='finance')!;
  assert.equal(folder.hiddenMetricCount,1);
  assert.equal(folder.metricCount,2);
  assert.deepEqual(folder.children.map(n=>[n.name,n.hiddenMetricCount,n.metricCount]),[['first.lua',1,2],['second.lua',1,1]]);
  // Searching hides navigation entries but never changes the scope of a counter.
  const filtered=namespaceTree(namespaces[1],'income',sales.visible);
  assert.equal(filtered[0].hiddenMetricCount,1);
  assert.equal(filtered[0].metricCount,2);
  assert.equal(filtered[0].children[0].children[0].hiddenMetricCount,0);
  const both=namespaceVisibility(namespaces,['finance','sales']);
  assert.equal(both.counts.get('finance')?.hiddenMetricCount,0);
  assert.equal(both.counts.get('finance')?.hiddenFunctionCount,0);
  const finance=namespaceVisibility(namespaces,['finance']);
  assert.equal(finance.counts.get('sales')?.hiddenMetricCount,0);
  assert.equal(finance.counts.get('sales')?.hiddenFunctionCount,0);
  assert.deepEqual(namespaceVisibility(namespaces,[]).counts,none.counts);
});


test('custom and absent layers remain visible exactly once in Other',()=>{
  const namespaces:NamespaceCatalog[]=['base','physical','semantic','custom','other','',undefined]
    .map((layer,index)=>({name:String(index),layer,exports:[]}));
  const groups=groupNamespacesByLayer(namespaces);
  assert.deepEqual(groups.map(g=>[g.id,g.namespaces.map(ns=>ns.name)]),[
    ['base',['0']],['physical',['1']],['semantic',['2']],['other',['3','4','5','6']],
  ]);
  assert.equal(groups.flatMap(g=>g.namespaces).length,namespaces.length);
  assert.deepEqual(groupNamespacesByLayer([]),[]);
});
