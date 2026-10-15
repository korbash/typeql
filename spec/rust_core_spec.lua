local tq=require('typeql')
local expect=require('spec.native_support')
local native=require('typeql.native')
local json=require('typeql.json')
describe('Rust core boundary',function()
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
  it('returns global Null rows and filters lexical visibility by declaration identity',function()
    local p=tq.project()
    local A=p:dimension('MatrixA')
    local B=p:dimension('MatrixB')
    local first=p:metric(A,'value',tq.Number)
    local second=p:metric(B,'value',tq.String)
    local matrix=tq.get_matrix(A,nil,{global=true})
    expect.equal(#matrix,2)
    local rows={};for _,row in ipairs(matrix) do rows[row.declaration]=row end
    expect.equal(rows[first].result,tq.Number)
    expect.equal(rows[second].result,tq.Null)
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
    expect.equal(require('typeql.result_type').is_nullable(metric.state(child).returns),true)
    expect.equal(metric.state(child).unused,true)
    expect.equal(metric.state(child).unused_origins[1],'HiddenDraft')
    local origins=native.request{operation='dependencies',method='origins',id=metric.state(child).native_id}
    expect.equal(origins[1],'HiddenDraft')
  end)
  it('constructs builtin formulas and infers public results in one Rust operation',function()
    local p=tq.project()
    local Item=p:catalog{name='AtomicItem',metrics={id=tq.returns(tq.Number),amount=tq.returns(tq.Number)},rows={{id=1,amount=5}}}
    local amount=Item.amount
    local gt=amount.gt
    local condition,requests=trace(function() return gt(amount,0) end)
    expect.equal(count(requests,'metric_operation'),1)
    expect.equal(count(requests,'metrics'),0)
    local choose=condition.choose
    local classified,choices=trace(function() return choose(condition,'positive','other') end)
    expect.equal(count(choices,'metric_operation'),1)
    expect.equal(count(choices,'metrics'),0)
    expect.one_of(tq.type_of(classified),{require('typeql.dimensions.set').literal('positive',tq.String),require('typeql.dimensions.set').literal('other',tq.String)})
    expect.contains(tq.compile_sql(classified),'CASE')
    local sum=amount.sum
    local grouped,aggregates=trace(function() return sum(amount,{by=Item.id}) end)
    expect.equal(count(aggregates,'metric_operation'),1)
    expect.contains(tq.compile_sql(grouped),'GROUP BY')
  end)
  it('narrows an entire record once and reports the narrowed type in its interface',function()
    local p=tq.project()
    local Item=p:catalog{name='RefinedItem',metrics={id=tq.returns(tq.Number),optional=tq.returns(tq.String,{nullable=true})},
      rows={{id=1,optional='present'},{id=2}}}
    local condition=Item.optional:is_not_null()
    collectgarbage('collect')
    local filtered,requests=trace(function() return Item:filter(condition) end)
    expect.equal(count(requests,'metric_refine'),1)
    expect.equal(count(requests,'sets','refine_metrics'),0)
    expect.equal(tq.type_of(filtered.optional),tq.String)
    local interface,metadata=trace(function() return filtered:interface({values={Item=Item,filtered=filtered}},{semantic=true}) end)
    expect.equal(count(metadata,'sets','interface'),1)
    for _,entry in ipairs(interface.metrics) do if entry.name=='optional' then
      expect.equal(tq.type_of(entry.metric),tq.String)
      return
    end end
    error('narrowed optional field is missing from the interface')
  end)
  it('computes union schemas together, including typed missing fields',function()
    local p=tq.project()
    local A=p:catalog{name='UnionA',metrics={id=tq.returns(tq.Number),amount=tq.returns(tq.Number)},rows={{id=1,amount=5}}}
    local B=p:catalog{name='UnionB',metrics={id=tq.returns(tq.Number)},rows={{id=2}}}
    local union,requests=trace(function() return tq.one_of{A,B} end)
    expect.equal(count(requests,'row_union_schema'),1)
    expect.equal(count(requests,'metrics','union_properties'),0)
    expect.one_of(tq.type_of(union.amount),{tq.Number,tq.Null})
    expect.contains(tq.compile_sql(union),'CAST(NULL AS NUMBER)')
  end)

  it('registers plans at declaration time and compiles without Lua graph discovery',function()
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
  it('infers builder results through the shared Rust public operation API',function()
    local p=tq.project()
    local Item=p:catalog{name='PublicBuilder',metrics={id=tq.returns(tq.Number)},rows={{id=1}}}
    local id=Item.id
    local literal=id.literal
    local value,requests=trace(function() return literal(id,'builder') end)
    expect.equal(count(requests,'metric_public'),1)
    expect.equal(count(requests,'sets','operation_type'),0)
    expect.equal(tq.type_of(value),require('typeql.dimensions.set').literal('builder',tq.String))
  end)
  it('registers type packets even when a native group projection is empty',function()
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
    local Pair=(a|b):named('Pair')
    local result,requests=trace(function() return D.display_form(a|b|c,{values={Pair=Pair}}) end)
    expect.equal(result.name,'"c" | Pair')
    expect.equal(count(requests,'sets','display_form'),1)
    expect.equal(count(requests,'sets','subtype'),0)
    expect.equal(count(requests,'sets','equal'),0)
    local result=D.display_form(a|c,{values={Wider=Pair}})
    expect.equal(result.name,'"a" | "c"')
  end)
  it('gets builtin method descriptors from Rust and binds every implementation',function()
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
  it('looks up catalogue data in Rust and preserves false values',function()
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
