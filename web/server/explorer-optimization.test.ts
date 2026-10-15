import test from 'node:test';
import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';

test('one open describes once and compact views reuse relationship rows and navigation across sessions',()=>{
  const output=execFileSync('lua5.4',['-e',`
    package.path='./lua/?.lua;./lua/?/init.lua;'..package.path
    local tq=require('typeql');local J=require('typeql.json');local N=require('typeql.native')
    local p=tq.project();local Row=p:dimension{name='Row',metrics={amount=tq.returns(tq.Number),label=tq.returns(tq.String)}}
    p:export{core={Row=Row}};local registry={project=p,base={Row=Row}}
    local inspection=require('typeql.inspection');local original=inspection.describe;local descriptions=0
    inspection.describe=function(...) descriptions=descriptions+1;return original(...) end
    local explorer=require('typeql.explorer');local calls={};local native=N.request
    N.request=function(r) local k=r.method or r.operation;calls[k]=(calls[k] or 0)+1;return native(r) end
    local resource=explorer.run(registry,{'--explorer',J.encode{method='resource'}});assert(resource.navigation and resource.navigationId)
    local opened=explorer.run(registry,{'--explorer',J.encode{method='open',selector={path='base.Row'},options={kind='graph',depth=1,direction='out'},compact=true}})
    assert(descriptions==1 and opened.document.name=='Row' and opened.view,'description was repeated')
    assert((calls.visible or 0)==0 and (calls.related or 0)==0 and calls.description==1,'semantic traversal used scalar calls')
    local first=opened.view;assert(first.dictionary and #first.dictionary.rows>0 and not first.navigation)
    local function view(input) return explorer.run(registry,{'--explorer',J.encode(input)}) end
    local request={method='view',version=opened.version,session=opened.session,compact=true,knownScope=first.scopeId,
      dictionaryId=first.dictionary.id,knownRows=first.dictionary.size,knownNavigation=resource.navigationId,
      options={kind='graph',depth=1,direction='out',order={'core'}}}
    local repeated=view(request);assert(#repeated.dictionary.rows==0 and not repeated.navigation and not repeated.scope)
    assert(repeated.edges[1]==first.edges[1] and repeated.connections[1]==first.connections[1])
    request.options.kind='types';view(request);assert(descriptions==1,'switching views rebuilt description')
    local other=explorer.run(registry,{'--explorer',J.encode{method='open',selector={path='base.Row.amount'},knownVersion=opened.version,knownNavigation=resource.navigationId,
      options={kind='graph',depth=1,direction='out',order={'core'}},compact=true}})
    assert(not other.resource.namespaces and not other.view.navigation,'common resources repeated across sessions')
    print(J.encode{first=#J.encode(first),repeated=#J.encode(repeated),rows=first.dictionary.size})
  `],{cwd:fileURLToPath(new URL('../../',import.meta.url)),encoding:'utf8',timeout:30000});
  const size=JSON.parse(output);assert.ok(size.repeated<size.first/2,output);
});
