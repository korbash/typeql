import test from 'node:test';
import assert from 'node:assert/strict';
import {namespaceTree,namespaceVisibility,groupNamespacesByLayer} from './testing/explorer.ts';
import type {NamespaceCatalog} from '../shared/inspection.ts';

test('internal imports do not enable dependency exports in the explorer',()=>{
  const namespaces:NamespaceCatalog[]=[
    {name:'totals',imports:['core'],exports:[{name:'totals',kind:'metric',semanticId:'totals'}]},
    {name:'core',exports:[{name:'price',kind:'metric',semanticId:'price'}]},
  ];
  const totals=namespaceVisibility(namespaces,['totals']);
  assert.deepEqual([...totals.visible.metrics],['totals']);
  assert.equal(totals.counts.get('core')?.hiddenMetricCount,1);
  const tree=namespaceTree(namespaces[0],'',totals.visible,new Set(['totals']));
  assert.equal(tree[0].graphMetricCount,1);
  assert.equal(tree[0].hiddenMetricCount,0);
  assert.equal(namespaceVisibility(namespaces,['totals','core']).counts.get('core')?.hiddenMetricCount,0);
});

test('namespace tree groups dimensions and functions together by domain and counts formula aliases once',()=>{
  const ns:NamespaceCatalog={name:'totals',exports:[
    {name:'Items',path:'namespaces.totals.Items',kind:'dimension',definition:{path:'lua/sample/base/items.lua',line:2},
      exportDefinition:{path:'lua/sample/semantic/analysis/item_totals.lua',line:3},metrics:[
        {name:'weight',path:'namespaces.totals.Items.weight',semanticId:'formula-one'},
        {name:'weight_alias',path:'namespaces.totals.Items.weight_alias',semanticId:'formula-one'}]},
    {name:'report',path:'namespaces.totals.report',semanticId:'function-one',kind:'function',definition:{path:'lua/sample/semantic/analysis/aggregates.lua',line:10}},
    {name:'report_alias',path:'namespaces.totals.report_alias',semanticId:'function-one',kind:'function',definition:{path:'lua/sample/semantic/analysis/aggregates.lua',line:10}},
  ]};
  const tree=namespaceTree(ns);
  assert.deepEqual(tree.map(n=>n.name),['analysis']);
  assert.equal(tree[0].children.length,2);
  assert.equal(tree[0].metricCount,1);assert.equal(tree[0].functionCount,1);
  assert.equal(tree[0].children[1].source,'lua/sample/semantic/analysis/item_totals.lua');
  assert.equal(tree[0].children[1].children[0].entry?.path,'namespaces.totals.Items');
  const filtered=namespaceTree(ns,'weight_alias');
  assert.equal(filtered.length,1);
  assert.deepEqual(filtered[0].children[0].children[0].children.map(n=>n.name),['weight_alias']);
  assert.equal(namespaceTree(ns,'no-such-metric').length,0);
  assert.equal(ns.exports.length,3);
});


test('hidden counts measure additions to enabled namespaces, including aliases across files',()=>{
  const metric=(namespace:string,name:string,semanticId:string,file:string)=>({
    name,path:'namespaces.'+namespace+'.'+name,kind:'metric' as const,semanticId,
    definition:{path:'lua/sample/semantic/analysis/'+file+'.lua',line:1},
    metrics:[{name,path:'namespaces.'+namespace+'.'+name,semanticId}],
  });
  const namespaces:NamespaceCatalog[]=[
    {name:'readings',exports:[metric('readings','amount','shared','first'),
      {name:'report',kind:'function',semanticId:'report'}]},
    {name:'analysis',exports:[metric('analysis','totals','shared','first'),
      metric('analysis','amount','different','first'),metric('analysis','weight_alias','different','second'),
      {name:'report_alias',kind:'function',semanticId:'report'},
      {name:'own_report',kind:'function',semanticId:'own-report'}]},
  ];
  const none=namespaceVisibility(namespaces,[]);
  assert.equal(none.counts.get('analysis')?.hiddenMetricCount,2);
  const readings=namespaceVisibility(namespaces,['readings']);
  assert.deepEqual(readings.counts.get('readings'),{metricCount:1,hiddenMetricCount:0,functionCount:1,hiddenFunctionCount:0});
  assert.deepEqual(readings.counts.get('analysis'),{metricCount:2,hiddenMetricCount:1,functionCount:2,hiddenFunctionCount:1});
  const tree=namespaceTree(namespaces[1],'',readings.visible);
  const folder=tree.find(n=>n.name==='analysis')!;
  assert.equal(folder.hiddenMetricCount,1);
  assert.equal(folder.metricCount,2);
  assert.deepEqual(folder.children.map(n=>[n.name,n.hiddenMetricCount,n.metricCount]),[['first.lua',1,2],['second.lua',1,1]]);
  // Searching hides navigation entries but never changes the scope of a counter.
  const filtered=namespaceTree(namespaces[1],'totals',readings.visible);
  assert.equal(filtered[0].hiddenMetricCount,1);
  assert.equal(filtered[0].metricCount,2);
  assert.equal(filtered[0].children[0].children[0].hiddenMetricCount,0);
  const both=namespaceVisibility(namespaces,['analysis','readings']);
  assert.equal(both.counts.get('analysis')?.hiddenMetricCount,0);
  assert.equal(both.counts.get('analysis')?.hiddenFunctionCount,0);
  const analysis=namespaceVisibility(namespaces,['analysis']);
  assert.equal(analysis.counts.get('readings')?.hiddenMetricCount,0);
  assert.equal(analysis.counts.get('readings')?.hiddenFunctionCount,0);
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
