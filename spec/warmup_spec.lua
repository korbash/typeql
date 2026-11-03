local tq=require('typeql')
local D=require('typeql.dimensions.core')
local N=require('typeql.namespaces')
local S=D.sets
local expect=require('spec.native_support')
describe('Warmup caches',function()
  it('describes a function when unrelated lexical bindings are unavailable',function()
    local scope={values=setmetatable({}, {__pairs=function() error('unavailable lexical binding') end})}
    local doc=require('typeql.inspection').describe(tq.is_subtype,{name='is_subtype',scope=scope,detail='hover'})
    expect.equal(doc.kind,'function')
    expect.equal(doc.parameters[1].name,'candidate')
    expect.equal(doc.parameters[2].name,'expected')
  end)
  it('blocks a saved recipe while its callable or arguments are absent',function()
    local native=require('typeql.native');local definitions=require('typeql.runtime.definitions')
    local missing=native.request{operation='allocate'}
    expect.falsy(definitions.recalculate{function_id=missing,arguments={}})
    expect.falsy(definitions.recalculate{function_id=missing,arguments={{kind='Object',value=missing}}})
  end)

  it('shares indexed imports and refreshes existing bundles after exports and dependencies change',function()
    local p=tq.project()
    local Row=p:dimension{name='WarmRow',metrics={amount=tq.returns(tq.Number)}}
    local one=p:metric(Row,'one',tq.Number,function(r) return r.amount end)
    local two=p:metric(Row,'two',tq.Number,function(r) return r.amount*2 end)
    p:export{first={Row=Row,one=one},second={two=two},report={}}
    p:import_namespaces{report={'first'}}
    local use=tq.use{p:namespace('report')}
    local context={values={use=use}}
    local index=N.import_index(context)
    expect.truthy(rawequal(index,N.import_index({values={use=use}})))
    expect.equal(#index.by_name['first.one'],1)
    expect.equal(#index.by_name['first.Row.amount'],1)
    expect.equal(#D.scope.candidates(context,'first.Row.amount'),1)
    expect.truthy(rawequal(use.one,one))
    p:export{first={two=two}}
    expect.truthy(rawequal(use.two,two))
    expect.falsy(rawequal(index,N.import_index(context)))
    p:import_namespaces{report={'second'}}
    expect.equal(use.one,nil)
    expect.equal(#N.selected(context),2)
    expect.equal(N.import_index(context).by_name.one,nil)
    expect.truthy(rawequal(use.two,two))
    D.declaration_changed(two)
    local changed=N.import_index(context)
    expect.falsy(rawequal(changed,index))
    local before=changed
    D.declaration_changed(two)
    expect.falsy(rawequal(before,N.import_index(context)))
  end)
  it('keeps local declaration identities separate from cached namespace imports',function()
    local p=tq.project();local Row=p:dimension('WarmLocalRow')
    local a=p:metric(Row,'same',tq.Number)
    local b=p:metric(Row,'same',tq.String)
    p:export{remote={same=a}}
    local use=tq.use{p:namespace('remote')}
    local imported={values={use=use}}
    local entry=D.scope.entry(b)
    local context={values={use=use,b=b},locals={b=true},path=entry.definition.path}
    local index=N.import_index(imported)
    local values=D.scope.candidates(context,'same')
    local identities={};for _,candidate in ipairs(values) do identities[candidate.value]=candidate end
    expect.truthy(identities[a]);expect.truthy(identities[b])
    expect.equal(identities[b].origin,'local')
    expect.truthy(rawequal(index,N.import_index(context)))
    expect.equal(#D.scope.candidates(imported,'same'),1)
  end)
  it('preserves a local metric name when the same declaration is imported under another name',function()
    local p=tq.project();local Row=p:dimension('WarmRenamedRow')
    local same=p:metric(Row,'same',tq.Number)
    p:export{remote={renamed=same}}
    local use=tq.use{p:namespace('remote')}
    local context={values={use=use,same=same},locals={same=true},
      path=D.scope.entry(same).definition.path}
    for _=1,2 do
      local candidates=D.scope.candidates(context,'same')
      expect.equal(#candidates,1)
      expect.truthy(rawequal(candidates[1].value,same))
      expect.equal(candidates[1].origin,'local')
      D.scope.with(context,function()
        expect.equal(tq.type_of(Row.same),tq.Number)
        expect.equal(tq.type_of(Row.remote.renamed),tq.Number)
      end)
    end
    -- Looking up the imported alias still returns one imported declaration.
    local candidates=D.scope.candidates(context,'renamed')
    expect.equal(#candidates,1)
    expect.equal(candidates[1].origin,'import')
    expect.truthy(rawequal(candidates[1].value,same))
    -- Without a requested name, the imported alias replaces the local entry.
    candidates=D.scope.candidates(context)
    expect.equal(#candidates,1)
    expect.equal(candidates[1].entry.name,'renamed')
    p:export{remote={same=same}}
    candidates=D.scope.candidates(context,'same')
    expect.equal(#candidates,1)
    expect.equal(candidates[1].origin,'import')
    expect.truthy(rawequal(candidates[1].value,same))
  end)
  it('builds graph labels in one batch and rebuilds them after registry and model edits',function()
    local p=tq.project();local A,B=p:dimension('WarmA'),p:dimension('WarmB')
    local registry={project=p,base={A=A,B=B},dimensions={Both=(A|B):named('Both')}}
    local graph=require('typeql.relationship_graph')
    local native=require('typeql.native');local original=native.request
    local batches=0
    native.request=function(r)
      if r.operation=='sets' and r.method=='display_form' then batches=batches+1 end
      return original(r)
    end
    local ok,value=pcall(graph.build,registry)
    native.request=original
    if not ok then error(value) end
    expect.equal(batches,1)
    local version=graph.ensure(registry)
    expect.equal(graph.ensure(registry),version)
    registry.dimensions.Renamed=registry.dimensions.Both;registry.dimensions.Both=nil
    expect.falsy(graph.ensure(registry)==version)
    local seen={};for _,node in ipairs(graph.build(registry).nodes) do seen[node.path]=true end
    expect.truthy(seen['dimensions.Renamed']);expect.falsy(seen['dimensions.Both'])
    local fresh=graph.ensure(registry)
    p:export{new={A=A}}
    expect.falsy(graph.ensure(registry)==fresh)
  end)
  it('preserves scalar names, components and declaration identities in the display batch',function()
    local p=tq.project();local A,B=p:dimension('WarmDisplayA'),p:dimension('WarmDisplayB')
    local Alias=(A|B):named('WarmDisplayAlias')
    local roots={A,B,Alias,Alias|tq.Null,A*B,tq.product{one=A,two=B}}
    local values={A=A,B=B,Alias=Alias,tq=tq}
    local expected={}
    for i,t in ipairs(roots) do expected[i]=D.display_form(t,{values=values}) end
    local context={values=values}
    D.prepare_display_forms(context,roots)
    local function compare(actual,wanted)
      expect.equal(actual.name,wanted.name);expect.equal(actual.tag,wanted.tag)
      expect.equal(actual.named,wanted.named)
      expect.truthy(rawequal(actual.dimension,wanted.dimension))
      expect.equal(#(actual.parts or {}),#(wanted.parts or {}))
      for i,part in ipairs(actual.parts or {}) do compare(part,wanted.parts[i]) end
      for i,name in ipairs(actual.field_names or {}) do expect.equal(name,wanted.field_names[i]) end
    end
    for i,t in ipairs(roots) do compare(D.display_form(t,context),expected[i]) end
  end)
  it('reuses known Lua types and decodes new nodes after the owner map was collected',function()
    local a,b=S.base('WarmDecodeA'),S.base('WarmDecodeB')
    local packet,preferred=S.prepare('union',a,b)
    local response=require('typeql.native').request(packet)
    local value=S.decode(response,preferred)
    local union=assert(S.from_key(value.type,value))
    local parts=S.state(union).parts
    expect.truthy(rawequal(parts[1],a) or rawequal(parts[2],a))
    packet=nil;preferred=nil;response=nil;collectgarbage('collect')
    expect.truthy(rawequal(S.from_key(value.type,value),union))
    expect.truthy(rawequal(S.from_key(S.state(a).key,value),a))
  end)
  it('sends source declarations once and refreshes unversioned child mutations and conflicting handles',function()
    local E=require('typeql.metric');local native=require('typeql.native')
    local source={tag='filter',key='warmup-live-source',input=E.unit_source(),conditions={}}
    local parent={tag='group',key='warmup-live-parent',input=source,dimensions={}}
    local function build(s) return E.build{type=tq.Number,source=s,expression={tag='literal',value=1}} end
    local first=build(parent)
    local before=native.request{operation='diagnostics'}
    build(parent)
    local after=native.request{operation='diagnostics'}
    expect.equal(after.source_registrations,before.source_registrations)
    local hidden=E.build{type=tq.Bool,unused=true,name='HiddenSourceCondition',expression={tag='literal',value=true}}
    source.conditions[1]=hidden
    local current=build(parent)
    local origins=native.request{operation='dependencies',method='origins',id=E.state(current).native_id}
    expect.equal(origins[1],'HiddenSourceCondition')
    source.conditions[1]=nil
    local cleared=build(parent)
    expect.equal(#native.request{operation='dependencies',method='origins',id=E.state(cleared).native_id},0)
    -- One semantic key can have multiple runtime objects. Switching objects
    -- must restore the declaration rather than trust a runtime-only receipt.
    local alternate={tag='filter',key=source.key,input=E.unit_source(),conditions={hidden}}
    build(alternate)
    local restored=build(parent)
    expect.equal(#native.request{operation='dependencies',method='origins',id=E.state(restored).native_id},0)
    -- A canonical native/legacy update invalidates the recorded Lua revision.
    native.request{operation='metric_create',metric={shape='scalar',source={tag='filter',key=source.key},
      source_data={tag='filter',key=source.key,conditions={E.state(hidden).native_id}}},scalar=S.prepare('scalar_result',tq.Number)}
    local retried=build(parent)
    expect.equal(#native.request{operation='dependencies',method='origins',id=E.state(retried).native_id},0)
    expect.truthy(first)
  end)
  it('refreshes source snapshots between metadata reads and cleans up failed reads',function()
    local A=require('typeql.ast');local E=require('typeql.metric')
    local condition=E.build{type=tq.Bool,expression={tag='literal',value=true}}
    local source={tag='filter',key='warmup-metadata-source',input=E.unit_source(),conditions={}}
    local first=A.read_sources(function()return A.source_revision(source) end)
    source.conditions[1]=condition
    local second=A.read_sources(function()return A.source_revision(source) end)
    expect.falsy(first==second)
    expect.raises('metadata read failure',function()A.read_sources(function()error('metadata read failure') end)end)
    source.conditions[1]=nil
    expect.falsy(A.read_sources(function()return A.source_revision(source) end)==second)
  end)
  it('confirms source updates only after a successful metric response',function()
    local E=require('typeql.metric');local native=require('typeql.native');local original=native.request
    local source={tag='filter',key='warmup-failed-send',input=E.unit_source(),conditions={}}
    local transmissions={}
    native.request=function(request)
      if request.operation=='metric_create' then
        transmissions[#transmissions+1]=#request.source_updates
        if #transmissions==1 then error('injected transport failure') end
      end
      return original(request)
    end
    local ok,err=pcall(function()
      local function build() return E.build{type=tq.Number,source=source,expression={tag='literal',value=1}} end
      expect.raises('injected transport failure',build)
      build();build()
      expect.truthy(transmissions[1]>0);expect.truthy(transmissions[2]>0);expect.equal(transmissions[3],0)
    end)
    native.request=original;if not ok then error(err) end
  end)
  it('keeps preferred aliases in fresh packets and resends nodes after a failed send',function()
    local A=S.base('WarmPacketA');local Alias=S.alias(A,'WarmPacketAlias')
    local first,preferred=S.prepare('nonnull',Alias)
    local second,again=S.prepare('nonnull',Alias)
    expect.truthy(not rawequal(preferred,again));expect.truthy(not rawequal(first.known,second.known))
    expect.truthy(rawequal(again[S.state(A).key],Alias))
    expect.truthy(rawequal(preferred[S.state(A).key],Alias))
    S.transport_result(first,false)
    local retried=S.prepare('nonnull',Alias);expect.truthy(#retried.nodes>0)
    local result=S.decode(require('typeql.native').request(retried),preferred)
    expect.truthy(rawequal(S.from_key(result.type,result),Alias))
    first=S.prepare('nonnull',Alias);expect.equal(#first.nodes,0)
  end)
  it('bounds packet combinations while retaining alias identity across eviction and GC',function()
    local A=S.base('WarmBoundedA');local aliases={}
    for i=1,300 do
      aliases[i]=S.alias(A,'WarmBounded'..i)
      local _,preferred=S.prepare('nonnull',aliases[i])
      expect.truthy(rawequal(preferred[S.state(A).key],aliases[i]))
    end
    collectgarbage('collect')
    local stats=S.cache_stats();expect.truthy(stats.packet_count<=128)
    expect.truthy(stats.packet_nodes<8192);expect.truthy(stats.packet_roots<8192)
    local _,preferred=S.prepare('nonnull',aliases[1])
    expect.truthy(rawequal(preferred[S.state(A).key],aliases[1]))
  end)
  it('reads positive and negative product field paths without a local result cache',function()
    local A,B=S.base('WarmPathA'),S.base('WarmPathB')
    local product=tq.product{axis=A,label=B}
    local before=S.cache_stats()
    local first=S.named_path(product,'axis');expect.truthy(first~=require('typeql.json').null)
    expect.equal(require('typeql.json').encode(first),require('typeql.json').encode(S.named_path(product,'axis')))
    local missing=S.named_path(product,'_size')
    expect.equal(missing,require('typeql.json').null);expect.equal(S.named_path(product,'_size'),missing)
    local after=S.cache_stats();expect.equal(after.named_path_misses-before.named_path_misses,4)
    expect.equal(after.named_path_hits-before.named_path_hits,0)
  end)
  it('combines ordinary resolution and application while keeping explicit apply available',function()
    local p=tq.project();local Row=p:dimension{name='WarmCombinedRow',metrics={amount=tq.returns(tq.Number)}}
    Row:from(p:table('WarmCombinedRows',{amount=Row.amount}))
    local direct=D.scope.with({values={Row=Row}},function()return Row.amount end)
    local decl=D.state(direct).decl
    local expected=D.apply(decl,Row)
    expect.equal(tq.type_of(direct),tq.type_of(expected))
    expect.equal(require('typeql.namespaces').semantic_id(direct),require('typeql.namespaces').semantic_id(expected))
    expect.equal(tq.compile_sql(direct),tq.compile_sql(expected))
  end)

  it('decodes a resolved winner with its own result alias among same-name declarations',function()
    local p=tq.project();local One=tq.Number:named('WarmLookupOne');local Two=tq.Number:named('WarmLookupTwo')
    local A=p:dimension{name='WarmAliasA',metrics={same=tq.returns(One)}}
    local B=p:dimension{name='WarmAliasB',metrics={same=tq.returns(Two)}}
    for _,owner in ipairs{B,A,B} do
      local value=D.scope.with({values={A=A,B=B}},function()return owner.same end)
      local explicit=D.apply(D.state(value).decl,owner)
      expect.truthy(rawequal(tq.type_of(value),tq.type_of(explicit)))
      expect.equal(tostring(tq.type_of(value)),owner==A and 'WarmLookupOne' or 'WarmLookupTwo')
    end
  end)

  it('keeps the published graph after temporary queries and invalidates public catalogue edits',function()
    local p=tq.project();local Row=p:dimension{name='WarmStableRow',metrics={amount=tq.returns(tq.Number)}}
    p:export{core={Row=Row}}
    local registry={project=p,base={Row=Row}}
    local graph=require('typeql.relationship_graph');local version=graph.ensure(registry)
    local native=require('typeql.native');local original=native.request;local prepares=0
    native.request=function(request)
      if request.operation=='explorer' and request.method=='prepare' then prepares=prepares+1 end
      return original(request)
    end
    local ok,err=pcall(function()
      for _=1,3 do local temporary=Row:assign{doubled=Row.amount*2};expect.equal(graph.ensure(registry),version) end
      expect.equal(prepares,0)
      local catalog={table.unpack(D.state(Row).catalog)}
      catalog[#catalog+1]=p:metric(Row,'published',tq.Number,function(r)return r.amount*3 end)
      D.catalog(Row,catalog)
      expect.falsy(graph.ensure(registry)==version);expect.equal(prepares,1)
    end)
    native.request=original;if not ok then error(err) end
  end)

end)
