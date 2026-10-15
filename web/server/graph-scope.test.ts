import test from 'node:test';
import assert from 'node:assert/strict';
import { graphNamespaceAdditions, graphNamespaceMetrics, namespaceGraphView, type GraphScope } from './testing/explorer.ts';
import type { GraphEdge } from './testing/explorer.ts';

const edge=(id:string,source:string,target:string,namespace:string,semanticId=id):GraphEdge=>({
  id,source,target,name:id,semanticId,file:'model.lua',exports:[{namespace,name:id}],
});
const scope:GraphScope={focus:'root',depth:1,direction:'out',query:'',data:{
  root:'root',nodes:['root','number','next','remote'].map(id=>({id,name:id})),
  edges:[edge('amount','root','number','sales','shared'),edge('alias','root','number','finance','shared'),
    edge('cost','root','number','finance'),edge('bridge','root','next','bridge'),
    edge('continued','next','number','sales'),edge('unrelated','remote','number','raw')],
}};

test('namespace preview excludes unrelated metrics and visible aliases before any toggle',()=>{
  const additions=graphNamespaceAdditions(scope,['sales'],['sales','finance','raw']);
  assert.deepEqual(additions.get('sales'),[]);
  assert.deepEqual(additions.get('finance')?.map(e=>e.name),['cost']);
  assert.deepEqual(additions.get('raw'),[]);
  assert.equal(namespaceGraphView(scope,['sales','finance']).edges.length-namespaceGraphView(scope,['sales']).edges.length,1);
  assert.deepEqual(graphNamespaceAdditions(scope,['sales','finance'],['finance']).get('finance'),[]);
  assert.deepEqual(graphNamespaceAdditions(scope,['sales'],['finance']).get('finance'),additions.get('finance'));
});

test('preview follows focus, direction, query, depth and newly reachable enabled metrics',()=>{
  assert.equal(graphNamespaceAdditions({...scope,focus:'remote'},[],['raw']).get('raw')?.length,1);
  assert.equal(graphNamespaceAdditions({...scope,direction:'in'},[],['finance']).get('finance')?.length,0);
  assert.equal(graphNamespaceAdditions({...scope,focus:'number',direction:'in'},['sales'],['finance']).get('finance')?.length,1);
  assert.equal(graphNamespaceAdditions({...scope,query:'amount'},['sales'],['finance']).get('finance')?.length,0);
  assert.equal(graphNamespaceAdditions(scope,['sales'],['bridge']).get('bridge')?.length,1);
  assert.equal(graphNamespaceAdditions({...scope,depth:2},['sales'],['bridge']).get('bridge')?.length,2);
});

test('preview counts only rows that fit the rendered graph limits',()=>{
  const many:GraphScope={...scope,data:{root:'root',nodes:[{id:'root',name:'root'},...Array.from({length:50},(_,i)=>({id:'n'+i,name:'n'+i}))],
    edges:Array.from({length:50},(_,i)=>edge('m'+i,'root','n'+i,'many'))}};
  const drawn=namespaceGraphView(many,['many']);
  assert.ok(drawn.edges.length<50);
  assert.equal(graphNamespaceAdditions(many,[],['many']).get('many')?.length,drawn.edges.length);
});

test('the focus keeps its own fields when there are more than eighteen result types',()=>{
  const wide:GraphScope={...scope,data:{root:'root',nodes:[{id:'root',name:'root'},...Array.from({length:22},(_,i)=>({id:'n'+i,name:'n'+i}))],
    edges:Array.from({length:22},(_,i)=>edge('m'+i,'root','n'+i,'core'))}};
  assert.equal(namespaceGraphView(wide,['core']).edges.length,22);
  assert.equal(graphNamespaceMetrics(wide,['core'],['core']).get('core')?.visible.length,22);
  assert.equal(graphNamespaceAdditions(wide,[],['core']).get('core')?.length,22);
});


test('enabled counters show rendered rows once under their selected namespace alias',()=>{
  const both=graphNamespaceMetrics(scope,['sales','finance'],['sales','finance','raw']);
  assert.deepEqual(both.get('sales')?.visible.map(e=>e.name),['amount']);
  assert.deepEqual(both.get('finance')?.visible.map(e=>e.name),['cost']);
  assert.deepEqual(both.get('raw')?.visible,[]);
  const finance=graphNamespaceMetrics(scope,['finance'],['sales','finance']);
  assert.deepEqual(finance.get('finance')?.visible.map(e=>e.name),['alias','cost']);
  assert.deepEqual(finance.get('sales')?.visible,[]);
  assert.deepEqual(finance.get('sales')?.additions,[]);
  assert.equal(graphNamespaceMetrics({...scope,query:'cost'},['finance'],['finance']).get('finance')?.visible.length,1);
  assert.equal(graphNamespaceMetrics({...scope,focus:'remote'},['finance'],['finance']).get('finance')?.visible.length,0);
});
