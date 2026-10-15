import test from 'node:test';
import assert from 'node:assert/strict';
import {native} from './testing/explorer.ts';

test('focus and metric context resolve stable declarations and missing anchors fall back to the new root',()=>{
  const root={id:'type:33',path:'base.Root',name:'Root'},child={id:'type:43',path:'base.Child',name:'Child'};
  const document={version:1,kind:'dimension',name:'Root',path:root.path,types:[root],metrics:[]};
  const graph={nodes:[root,child,{id:'type:42',path:'base.Other',name:'Other'}],edges:[{id:'child',name:'child',source:root.id,target:child.id,file:'model.lua'}]};
  const options={kind:'graph',depth:1,direction:'out',focus:'type:32',context:'type:42',
    focusLink:{path:root.path,name:'Root'},contextLink:{path:child.path,name:'Child'}};
  const restored=native('fixture_view',{document,graph,options});
  assert.equal(restored.focus,root.id);assert.equal(restored.context,child.id);assert.equal(restored.incoming,1);
  assert.ok(restored.nodes.some((n:any)=>n.id===root.id));
  const removed=native('fixture_view',{document,graph,options:{...options,focus:'type:42',focusLink:{name:'Other',path:'base.Removed'},contextLink:{name:'Child',path:'base.Removed'}}});
  assert.equal(removed.focus,root.id);assert.equal(removed.context,root.id);
});
