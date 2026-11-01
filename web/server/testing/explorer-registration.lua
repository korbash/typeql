local tq=require('typeql');local N=require('typeql.native');local J=require('typeql.json')
assert(require('typeql.explorer').run({}, {'--warmup'}).ready==false, 'ordinary SDK values have no Explorer graph')
    local calls={};local original=N.request
    N.request=function(request) local key=request.method or request.operation;calls[key]=(calls[key] or 0)+1;return original(request) end
    local p=tq.project();local Row=p:dimension{name='CacheRow',metrics={amount=tq.returns(tq.Number)}}
    p:export{core={Row=Row}}
    local registry={project=p,base={Row=Row},metrics={}}
    local graph=require('typeql.relationship_graph');local explorer=require('typeql.explorer')
    assert(explorer.run(registry,{'--warmup'}).ready)
    assert(calls.prepare==1 and calls.publish==1,'warmup did not prepare and publish the graph')
    local version=graph.ensure(registry)
    assert(explorer.run(registry,{'--warmup'}).ready)
    local resource=explorer.run(registry,{'--explorer',J.encode{method='resource'}})
    assert(resource.version==version and resource.navigation,'first resource missed the warm graph')
    assert(calls.prepare==1 and calls.publish==1,'warmup or first resource rebuilt the graph')
    local document,graphDocument=explorer.inspect(registry,{path='base.Row'})
    graph.ensure(registry)
    calls={}
    for i=1,3 do
      graph.ensure(registry)
      local view=N.request{operation='explorer',method='open',document=document,graphDocument=graphDocument,options={depth=1,direction='out',kind='graph'}}.view
      assert(not view.reset and #view.nodes>0)
    end
    assert((calls.identity_reference or 0)==0 and (calls.prepare or 0)==0,'view rebuilt graph registration')
    local extra=p:metric(Row,'extra',tq.Number,function(r) return r.amount*2 end);p:export{core={extra=extra}}
    assert(graph.ensure(registry)~=version,'new export did not invalidate graph')
    assert((calls.prepare or 0)==1)
    version=graph.ensure(registry);calls={}
    p:describe_namespaces{core={title='Changed'}}
    assert(graph.ensure(registry)~=version,'namespace decoration did not invalidate graph')
    p:export{other={Row=Row}};version=graph.ensure(registry)
    p:import_namespaces{other={'core'}};assert(graph.ensure(registry)~=version,'imports did not invalidate graph')
    version=graph.ensure(registry)
    local D=require('typeql.dimensions.core');local members={}
    for i,decl in ipairs(D.state(Row).catalog) do members[i]=decl end
    members[#members+1]=p:metric(Row,'fresh',tq.Number,function(r) return r.amount*3 end)
    D.catalog(Row,members)
    assert(graph.ensure(registry)~=version,'changed dimension catalogue did not invalidate graph')
    local catalog=require('typeql.namespaces').catalog(p);local found=false
    for _,ns in ipairs(catalog) do for _,exp in ipairs(ns.exports) do for _,m in ipairs(exp.metrics) do if m.name=='fresh' then found=true end end end end
    assert(found,'namespace index retained the old dimension catalogue')
    version=graph.ensure(registry);calls={}
    Row:named('Temporary alias')
    require('typeql.namespaces').catalog(p)
    assert((calls.index or 0)==0,'unchanged shared catalogue invalidated namespace index')
    assert(graph.ensure(registry)==version and (calls.prepare or 0)==0,'temporary alias invalidated graph registration')
    version=graph.ensure(registry);registry.metrics.raw_alias=extra
    assert(graph.ensure(registry)~=version,'raw registry address did not invalidate graph')
    version=graph.ensure(registry);calls={};assert(graph.ensure(registry)==version)
    assert((calls.prepare or 0)==0 and (calls.identity_reference or 0)==0)
    print('ok')
  
