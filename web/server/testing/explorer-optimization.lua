local tq=require('typeql');local J=require('typeql.json')
local p=tq.project();local Row=p:dimension{name='Row',metrics={amount=tq.returns(tq.Number),label=tq.returns(tq.String)}}
p:export{core={Row=Row}};local registry={project=p,base={Row=Row}}
local explorer=require('typeql.explorer')
local request={method='open',selector={path='base.Row'},options={kind='graph',depth=1,direction='out'}}
local function open() return explorer.run(registry,{'--explorer',J.encode(request)}) end
local first=open();local repeated=open()
assert(first.document.name=='Row' and first.view and first.view.scope)
assert(not first.session and not first.view.dictionary)
assert(J.encode(first.view)==J.encode(repeated.view))
request.options.kind='types';assert(open().view)
print(J.encode{first=#J.encode(first),repeated=#J.encode(repeated)})
