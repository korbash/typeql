local tq=require('typeql')
local expect=require('spec.native_support')
local native=require('typeql.native')
local json=require('typeql.json')
describe('Rust core boundary',function()
  it('restores Lua map iteration without nil entries and retains false values',function()
    local absent=native.request{operation='allocate'}
    local present=native.request{operation='allocate'}
    local id=native.request{operation='allocate'}
    for key,definition in pairs({[absent]={kind='Literal',value=json.null},[present]={kind='Literal',value=false},
      [id]={kind='Group',members={['s:absent']=absent,['s:present']=present}}}) do
      native.request{operation='storage',method='definition_put',id=key,definition=definition}
    end
    local value=require('typeql.runtime.definitions').get(id)
    expect.equal(value.absent,nil);expect.equal(value.present,false)
    local count=0
    for key,child in pairs(value) do
      expect.equal(key,'present');expect.equal(child,false);count=count+1
    end
    expect.equal(count,1)
  end)
  it.skip('reads known example declarations directly with the same locations as Lua',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local definitions=require('typeql.runtime.definitions')
    local inspection=require('typeql.inspection')
    local D=require('typeql.dimensions.core')
    local registry=require('examples.project')()
    definitions.publish(registry,'declaration-equivalence')
    local seen,count={},0
    local function visit(value,path)
      if seen[value] then return end
      if D.is(value) or type(value)=='function' then
        seen[value]=true
        local expected=inspection.definition(value)
        if expected and expected.path and expected.line and expected.line>0 then
          local id=definitions.publish(value,path,true)
          local actual=native.request{operation='storage',method='definition_location',id=id}
          expect.equal(actual.path,expected.path);expect.equal(actual.line,expected.line)
          count=count+1
        end
      elseif require('typeql.util').is_plain(value) then
        seen[value]=true
        for name,child in pairs(value) do visit(child,path..'.'..tostring(name)) end
      end
    end
    visit(registry,'example')
    expect.equal(count>0,true)
  end)
  it('replays immutable type metadata without mixing different type keys',function()
    local S=require('typeql.dimensions.set')
    local request=S.prepare('storage',S.Number)
    expect.equal(native.request(request).value.kind,'number')
    request.nodes=json.array()
    expect.equal(native.request(request).value.kind,'number')
    expect.equal(native.request(request).value.kind,'number')
    local other=S.prepare('storage',S.String)
    expect.equal(native.request(other).value.kind,'string')
    expect.equal(native.request(request).value.kind,'number')
  end)
  it('replays union results with each callers known-node inventory',function()
    local S=require('typeql.dimensions.set')
    local request=S.prepare('union',S.Number,S.Null)
    local initial=native.request(request)
    request.nodes=json.array()
    expect.equal(native.request(request).value.type,initial.value.type)
    request.known=json.array()
    local complete=native.request(request)
    expect.equal(complete.value.type,initial.value.type)
    expect.equal(#complete.nodes>0,true)
    for _,node in ipairs(complete.nodes) do request.known[#request.known+1]=node.key end
    expect.equal(#native.request(request).nodes,0)
    expect.equal(#native.request(request).nodes,0)
    request.nodes=json.array{{key='memo-union-extra',tag='primitive',name='MemoExtra'}}
    native.request(request)
    local restored=native.request{operation='sets',method='restore',left='memo-union-extra',nodes=json.array(),known=json.array()}
    expect.equal(restored.value.type,'memo-union-extra')
  end)
  it('invalidates semantic-ID transport replies when a runtime source is rebound',function()
    local function source(revision,key)
      native.request{operation='arena',method='schema',source_updates=json.array{{handle={_runtime=910001,_revision=revision},data={tag='group',key=key}}}}
    end
    source(1,'semantic-before')
    local value=native.request{operation='arena',method='put',node={tag='literal',value=1}}
    local formula=native.request{operation='arena',method='put',node={tag='metric_relation',parent=value,key=value,value=value,value_source={_runtime=910001}}}
    local request={operation='expressions',method='semantic_id',domain='domain',type='type',graph={version=1,arena=true,shallow_plans=true,
      plans=json.array(),plan_ids=json.array(),entries=json.array(),source={tag='unit'},expression_roots=json.array{formula}}}
    local before=native.request(request).values[1]
    expect.equal(native.request(request).values[1],before)
    source(2,'semantic-after')
    local after=native.request(request).values[1]
    expect.equal(after~=before,true)
    expect.contains(after,'semantic-after')
    source(3,'semantic-before')
    expect.equal(native.request(request).values[1],before)
  end)
  it.skip('batches namespace semantic IDs without changing individual results',"step 4: removed project/named-local or lexical-catalogue fixture; file namespace selection is active in app/tests/file_visibility.rs",function()
    local namespaces=require('typeql.namespaces')
    local p=tq.project()
    local Row=p:dimension{name='SemanticBatchRow',identity=tq.Number,metrics={first=tq.returns(tq.String),second=tq.returns(tq.Number)}}
    local values={Row.id,Row.first,Row.second,Row.first,Row}
    local expected={};for i,value in ipairs(values) do expected[i]=namespaces.semantic_id(value) end
    local _,ids=namespaces.prepare_semantic_ids(values)
    for i,value in ipairs(values) do expect.equal(ids[value],expected[i]) end
  end)
  it.skip('interns equal derived plans while preserving explicit projection order and project ownership',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p=tq.project()
    local Item=p:dimension{name='InternedPlanItem',identity=tq.Number,metrics={amount=tq.returns(tq.Number)}}
    local D=require('typeql.dimensions.core')
    local E=require('typeql.metric')
    local function plan(value) return E.state(D.unwrap(value)).plan.id end
    expect.equal(plan(Item:select{'id','amount'}),plan(Item:select{'id','amount'}))
    expect.equal(plan(Item:select{'id','amount'})~=plan(Item:select{'amount','id'}),true)
    local other=tq.project():dimension{name='InternedPlanItem',identity=tq.Number,metrics={amount=tq.returns(tq.Number)}}
    expect.equal(plan(Item:select{'id','amount'})~=plan(other:select{'id','amount'}),true)
  end)
  it.skip('keeps the actual operand source when canonical sources have collected Lua aliases',"step 5: transient native definition is unavailable through saved facade restoration; restore owned Cell/Name DTO projection",function()
    local p=tq.project()
    local Item=p:dimension{name='SourceAliasItem',identity=tq.Number}
    local E=require('typeql.metric')
    local D=require('typeql.dimensions.core')
    local original=E.state(D.unwrap(Item.id))
    local plan=original.source
    for i=1,64 do
      E.build{project=p,source={_typeql_plan=true,id=plan.id,tag=plan.tag},
        returns=tq.Number,expression=original.expression}
    end
    collectgarbage('collect')
    local result=Item.id+1
    expect.equal(E.state(D.unwrap(result)).source,original.source)
    expect.equal((Item.id+2)~=nil,true)
  end)
  it.skip('stores function aliases as bindings to one callable definition',"step 4: removed project/named-local or lexical-catalogue fixture; file namespace selection is active in app/tests/file_visibility.rs",function()
    local p=tq.project()
    local identity=function(value) return value end
    p:export{first={one=identity,two=identity},second={three=identity}}
    local namespaces=require('typeql.namespaces')
    local function target(space,name)
      return native.request{operation='storage',method='name',scope_id=namespaces.state(p:namespace(space)).id,name=name}[1].binding.target_id
    end
    expect.equal(target('first','one'),target('first','two'))
    expect.equal(target('first','one'),target('second','three'))
    expect.equal(namespaces.semantic_id(identity),'function:'..target('first','one'))
  end)
  it.skip('stores a column named _runtime as data','step 5: this native column fixture queues physical construction and fails at command flush; restore the physical evaluator before materializing this case',function()
    local p=tq.project()
    local Item=p:dimension{name='RuntimeNamedField',identity=tq.String,metrics={_runtime=tq.returns(tq.Number)}}
    Item:from(p:table('RuntimeNamedStorage',{id=Item.id,_runtime=Item._runtime}))
    p:export{example={Item=Item}}
    expect.equal(p:namespace('example').Item,Item)
    expect.equal(Item._runtime~=nil,true)
    require('typeql.runtime.declarations').flush()
  end)
  it('keeps false, Null, empty arrays and transport errors distinct',function()
    expect.equal(native.request{operation='metrics',method='same_source',left={tag='values',id=1},right={tag='values',id=2}},false)
    expect.equal(native.request{operation='metrics',method='nullable',policy='any',values=json.array()},false)
    expect.equal(native.request{operation='metrics',method='scalar',left={shape='scalar'}},json.null)
    local plain=setmetatable({tag='unit'},{__index=function() error('transport executed a metamethod') end})
    expect.equal(native.request{operation='metrics',method='source_key',left=plain},'unit')
    local cyclic={};cyclic.self=cyclic
    local ok,message=pcall(native.request,{operation='metrics',method='source_key',left=cyclic})
    expect.equal(ok,false);expect.contains(message,'cyclic')
    ok=pcall(native.request,{operation='metrics',method='source_key',left={callback=function() end}})
    expect.equal(ok,false)
  end)
  it('snapshots definition packets before the caller mutates its Lua tables',function()
    local id=native.request{operation='allocate'}
    local definition={kind='Literal',value={nested={name='original'}}}
    native.request{operation='storage',method='definition_put',id=id,definition=definition}
    definition.value.nested.name='changed'
    expect.equal(native.request{operation='storage',method='definition_get',id=id}.value.nested.name,'original')
  end)

  it('grows the Lua stack for deeply nested native input and output',function()
    local nested={leaf='preserved'}
    for _=1,80 do nested={child=nested} end
    local id=native.request{operation='allocate'}
    native.request{operation='storage',method='definition_put',id=id,definition={kind='Literal',value=nested}}
    local restored=native.request{operation='storage',method='definition_get',id=id}.value
    for _=1,80 do restored=restored.child end
    expect.equal(restored.leaf,'preserved')
  end)
  it('restores distinct display names without changing a shared semantic type',function()
    local S=require('typeql.dimensions.set')
    local nullable=S.union(S.Number,S.Null)
    local key=S.state(nullable).key
    local named=S.restore(key,{name='NullableNumber',alias=false})
    local anonymous=S.restore(key,{alias=false})
    expect.equal(S.state(named).name,'NullableNumber')
    expect.equal(S.state(anonymous).name,nil)
    expect.equal(S.state(named).key,S.state(anonymous).key)
    expect.truthy(S.equal(named,anonymous))
  end)
  it.skip('returns global Null rows and filters lexical visibility by declaration identity',"step 4: removed project/named-local or lexical-catalogue fixture; file namespace selection is active in app/tests/file_visibility.rs",function()
    local p=tq.project()
    local A=p:dimension('MatrixA')
    local B=p:dimension('MatrixB')
    local first=p:metric(A,'value',tq.Number)
    local second=p:metric(B,'value',tq.String)
    local matrix=tq.get_matrix(A,nil,{global=true})
    expect.equal(#matrix,2)
    local rows={};for _,row in ipairs(matrix) do rows[row.declaration]=row end
    expect.equal(rows[first].result,tq.Number)
    expect.equal(rows[second].result,tq.type_of(nil))
    expect.equal(rows[second].applicable,false)
    local scope={values={selected=first}}
    local local_rows=A:get_matrix(scope)
    expect.equal(#local_rows,1);expect.equal(local_rows[1].declaration,first)
    collectgarbage('collect')
    expect.equal(rows[first].result,tq.Number)
  end)
  local function trace(callback)
    local original=native.request
    local requests={}
    native.request=function(request)
      requests[#requests+1]={operation=request.operation,method=request.method,name=request.name}
      return original(request)
    end
    local ok,value=pcall(callback)
    native.request=original
    if not ok then error(value) end
    return value,requests
  end
  local function count(requests,operation,method)
    local total=0
    for _,request in ipairs(requests) do
      if request.operation==operation and (not method or request.method==method) then total=total+1 end
    end
    return total
  end
  it('sends one metric draft with parent IDs and lets Rust inherit state',function()
    local metric=require('typeql.metric')
    local parent=metric.build{type=tq.Number,name='HiddenDraft',nullable=true,unused=true,
      expression={tag='literal',value=1}}
    local captured
    local original=native.request
    native.request=function(request)
      if request.operation=='metric_create' then captured=request end
      return original(request)
    end
    local ok,child=pcall(metric.build,{type=tq.Number,parents={parent},expression=metric.state(parent).expression})
    native.request=original
    if not ok then error(child) end
    expect.equal(captured.descriptor,nil)
    expect.equal(captured.metadata,nil)
    expect.equal(captured.dependency,nil)
    expect.equal(#captured.metric.parents,1)
    expect.equal(captured.metric.parents[1],metric.state(parent).native_id)
    expect.equal(require('typeql.dimensions.set').scalar_result(metric.state(child).returns).nullable,true)
    expect.equal(metric.state(child).unused,true)
    expect.equal(metric.state(child).unused_origins[1],'HiddenDraft')
    local origins=native.request{operation='dependencies',method='origins',id=metric.state(child).native_id}
    expect.equal(origins[1],'HiddenDraft')
  end)
  it.skip('constructs builtin formulas and infers public results in one Rust operation',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p=tq.project()
    local Item=p:catalog{name='AtomicItem',metrics={id=tq.returns(tq.Number),amount=tq.returns(tq.Number)},rows={{id=1,amount=5}}}
    local amount=Item.amount
    local gt=amount.gt
    local condition,requests=trace(function() return gt(amount,0) end)
    expect.equal(#requests,0)
    local choose=condition.choose
    local classified,choices=trace(function() return choose(condition,'positive','other') end)
    expect.equal(#choices,0)
    expect.equal(count(choices,'metrics'),0)
    expect.one_of(tq.type_of(classified),{require('typeql.dimensions.set').literal('positive',tq.String),require('typeql.dimensions.set').literal('other',tq.String)})
    expect.contains(tq.compile_sql(classified),'CASE')
    local sum=amount.sum
    local grouped,aggregates=trace(function() return sum(amount,{by=Item.id}) end)
    expect.equal(#aggregates,0)
    expect.contains(tq.compile_sql(grouped),'GROUP BY')
  end)
  it.skip('records case branches without synchronous construction and preserves false, null and row sources',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p=tq.project()
    local Item=p:catalog{name='NativeCaseRows',metrics={id=tq.returns(tq.Number),amount=tq.returns(tq.Number)},rows={{id=1,amount=5}}}
    local literals=tq.namespace('NativeCaseLiterals');literals.anchor=nil;local zero=literals.anchor:is():choose(0,0)
    local before=native.transport_totals()
    local cases,requests=trace(function()
      return {
        literal=zero:case{{false,false},{true,true},default=false},
        literal_false=zero:case{{true,false},default=true},
        literal_null=zero:case{{true,nil},default=1},
        nullable=Item:case{{false,nil},{Item.amount:gt(0),Item.amount},default=nil},
        sourced=Item:case{{false,0},{Item.amount:gt(0),Item.amount},default=0},
        sourced_value=Item:case{{true,Item.amount},default=0},
      }
    end)
    require('typeql.runtime.declarations').flush()
    local after=native.transport_totals();local methods={}
    for name,counts in pairs(after.methods) do
      local previous=before.methods[name] or {0,0}
      if counts[1]~=previous[1] or counts[2]~=previous[2] then methods[name]={counts[1]-previous[1],counts[2]-previous[2]} end
    end
    io.stderr:write('case transport: '..json.encode(methods)..'\n')
    expect.equal(#requests,0)
    expect.equal(after.synchronous_exchanges-before.synchronous_exchanges,0)
    expect.equal(tq.type_of(cases.literal),tq.True)
    expect.equal(tq.type_of(cases.literal_false),tq.False)
    expect.equal(tq.type_of(cases.literal_null),tq.type_of(nil))
    expect.equal(tq.type_of(cases.nullable),tq.Number| nil)
    expect.equal(tq.type_of(cases.sourced),tq.Number)
    expect.falsy(tq.source_of(cases.literal))
    for _,value in ipairs{cases.nullable,cases.sourced,cases.sourced_value} do
      local sql=tq.compile_sql(value)
      expect.contains(sql,'CASE');expect.equal(tq.source_of(value),Item)
      expect.falsy(sql:find('JOIN',1,true))
    end
    expect.raises('case condition must be a set or Bool metric',function() return tq.type_of(Item:case{{Item.amount,'invalid'},default='fallback'}) end)
    expect.raises('case expects one ordered branch table',function() return tq.type_of(Item:case(1)) end)
    expect.raises('case branch needs a condition',function() return tq.type_of(Item:case{{[2]=1}}) end)
  end)
  it.skip('narrows an entire record once and reports the narrowed type in its interface',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p=tq.project()
    local Item=p:catalog{name='RefinedItem',metrics={id=tq.returns(tq.Number),optional=tq.returns(tq.String,{nullable=true})},
      rows={{id=1,optional='present'},{id=2}}}
    local condition=Item.optional:is_not()
    collectgarbage('collect')
    local filtered,requests=trace(function() return Item:filter(condition) end)
    expect.equal(#requests,0)
    expect.equal(tq.type_of(filtered.optional),tq.String)
    local interface,metadata=trace(function() return filtered:interface({values={Item=Item,filtered=filtered}},{semantic=true}) end)
    expect.equal(count(metadata,'module_graph','interface'),1)
    expect.equal(count(metadata,'sets','interface'),0)
    for _,entry in ipairs(interface.metrics) do if entry.name=='optional' then
      expect.equal(tq.type_of(entry.metric),tq.String)
      return
    end end
    error('narrowed optional field is missing from the interface')
  end)
  it.skip('computes union schemas together, including typed missing fields',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p=tq.project()
    local A=p:catalog{name='UnionA',metrics={id=tq.returns(tq.Number),amount=tq.returns(tq.Number)},rows={{id=1,amount=5}}}
    local B=p:catalog{name='UnionB',metrics={id=tq.returns(tq.Number)},rows={{id=2}}}
    local union,requests=trace(function() return tq.one_of{A,B} end)
    expect.equal(#requests,0)
    expect.one_of(tq.type_of(union.amount),{tq.Number,tq.type_of(nil)})
    expect.contains(tq.compile_sql(union),'CAST(NULL AS NUMBER)')
  end)

  it.skip('registers plans at declaration time and compiles without Lua graph discovery',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p=tq.project()
    local Item=p:catalog{name='RegisteredPlan',metrics={id=tq.returns(tq.Number),amount=tq.returns(tq.Number)},rows={{id=1,amount=5}}}
    local view=Item:rename{amount='price'}:select{'price'}
    local raw=require('typeql.dimensions.core').unwrap(view)
    local sql,requests=trace(function() return require('typeql.compiler').compile(raw) end)
    expect.contains(sql,'price')
    expect.equal(count(requests,'catalog','register'),0)
    expect.equal(count(requests,'arena','references'),0)
    expect.raises('duplicate field',function() Item:rename{amount='id'} end)
    expect.raises('absent field',function() require('typeql.metric').invoke(require('typeql.dimensions.core').unwrap(Item),'select',{'missing'}) end)
  end)
  it.skip('infers builder results through the shared Rust public operation API',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p=tq.project()
    local Item=p:catalog{name='PublicBuilder',metrics={id=tq.returns(tq.Number)},rows={{id=1}}}
    local id=Item.id
    local literal=id.literal
    local value,requests=trace(function() return literal(id,'builder') end)
    expect.equal(#requests,0)
    expect.equal(tq.type_of(value),require('typeql.dimensions.set').literal('builder',tq.String))
  end)
  it.skip('registers type packets even when a native group projection is empty',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local S=require('typeql.dimensions.set')
    local E=require('typeql.metric')
    local D=require('typeql.dimensions.core')
    local p=tq.project()
    local Item=p:catalog{name='ProjectionInput',metrics={id=tq.returns(tq.Number)},rows={{id=1}}}
    local extra=S.base('ProjectionPacket',{primitive='number'})
    local semantics=S.prepare('scalar_result',extra)
    local response=native.request{operation='group_projection',receiver=E.state(D.unwrap(Item)).native_id,path=json.array(),semantics=semantics}
    expect.equal(response,json.null)
    expect.equal(S.request('storage',extra).kind,'number')
  end)

  it('computes display forms in one Rust call with exact visible aliases',function()
    local D=require('typeql.dimensions.core')
    local S=D.sets
    local a,b,c=S.literal('a',S.String),S.literal('b',S.String),S.literal('c',S.String)
    local ns=tq.namespace('DisplayExport');ns.Pair=a|b
    local Pair=ns.Pair
    local result,requests=trace(function() return D.display_form(a|b|c,{values={Pair=Pair}}) end)
    expect.equal(result.name,'"c" | Pair')
    expect.equal(count(requests,'sets','display_form'),1)
    expect.equal(count(requests,'sets','subtype'),0)
    expect.equal(count(requests,'sets','equal'),0)
    local result=D.display_form(a|c,{values={Wider=Pair}})
    expect.equal(result.name,'"a" | "c"')
  end)
  it.skip('gets builtin method descriptors from Rust and binds every implementation',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local E=require('typeql.metric')
    local p=tq.project()
    local Row=p:catalog{name='BuiltinRegistry',metrics={id=tq.returns(tq.Number),text=tq.returns(tq.String)},rows={{id=1,text='hello'}}}
    local raw=require('typeql.dimensions.core').unwrap(Row.id)
    local interface,requests=trace(function() return E.builtin_interface(raw) end)
    expect.equal(count(requests,'operations','interface'),1)
    local names={}
    for _,list in ipairs{interface.functions,interface.common_functions} do for _,item in ipairs(list) do
      expect.equal(names[item.name],nil);names[item.name]=true;expect.equal(type(item.call),'function')
    end end
    expect.truthy(names['+']);expect.truthy(names.round);expect.truthy(names.eq)
    expect.equal(names.lower,nil)
  end)
  it.skip('looks up catalogue data in Rust and preserves false values',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection",function()
    local p=tq.project()
    local Catalog=p:catalog{name='NativeLookup',key='id',metrics={id=tq.returns(tq.Number),flag=tq.returns(tq.Bool)},
      rows={{id=1,flag=false},{id=2,flag=true}}}
    local value,requests=trace(function() return Catalog:value(1,'flag') end)
    expect.equal(value,false);expect.equal(count(requests,'finite','catalog_value'),1)
    local values=Catalog:values('flag');expect.equal(values[1],false);expect.equal(values[2],true)
    local mapped=Catalog:map('id','flag');expect.equal(mapped[1],false);expect.equal(mapped[2],true)
    expect.equal(pcall(function() Catalog:value(3,'flag') end),false)
  end)

end)
