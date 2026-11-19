local tq=require('typeql')
local expect=require('spec.native_support')
local native=require('typeql.native')
local json=require('typeql.json')
describe('Rust core boundary',function()
  it('reads the storage kind from the supplied type',function()
    local S=require('typeql.dimensions.set')
    local request=S.prepare('storage',S.Number)
    expect.equal(native.request(request).value.kind,'number')
    expect.equal(native.request(request).value.kind,'number')
    expect.equal(native.request(request).value.kind,'number')
    local other=S.prepare('storage',S.String)
    expect.equal(native.request(other).value.kind,'string')
    expect.equal(native.request(request).value.kind,'number')
  end)
  it('returns union shapes for the requesting caller',function()
    local S=require('typeql.dimensions.set')
    local request=S.prepare('union',S.Number,S.Null)
    local initial=native.request(request)
    expect.equal(native.request(request).value.type,initial.value.type)
    request.known=json.array()
    local complete=native.request(request)
    expect.equal(complete.value.type,initial.value.type)
    expect.equal(#complete.nodes>0,true)
    for _,node in ipairs(complete.nodes) do request.known[#request.known+1]=node.key end
    expect.equal(#native.request(request).nodes,0)
    expect.equal(#native.request(request).nodes,0)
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

  it('shares one ordinary Lua function across namespace aliases',function()
    local identity=function(value) return value end
    local first,second=tq.namespace('CallableFirst'),tq.namespace('CallableSecond')
    first.one=identity;first.two=identity;second.three=identity
    expect.equal(first.one, identity)
    expect.equal(first.one, first.two)
    expect.equal(first.one, second.three)
    expect.equal(second.three(false),false)
    local function address(namespace,name)
      local object=native.request{operation='module_graph',method='namespace_object',namespace=namespace,name=name}
      expect.equal(object.kind,'Callable')
      return object.value
    end
    local key=address('CallableFirst','one')
    expect.equal(address('CallableFirst','two').selector,key.selector)
    expect.equal(address('CallableSecond','three').selector,key.selector)
  end)
  it('compiles a physical column named _runtime as data',function()
    local ns=tq.file_namespace('runtime_column')
    ns.Item=tq.dimension(tq.String)
    local Item=ns.Item.with_namespace(ns)
    Item:declare('id',tq.String,{inverse=true})
    Item:declare('_runtime',tq.Number)
    require('spec.saved_support').bind(Item,{'id','_runtime'},'runtime_named_storage')
    expect.equal(tq.type_of(Item._runtime),tq.Number)
    local sql=tq.compile_sql(Item)
    expect.contains(sql,'"_RUNTIME"')
    expect.contains(sql,'AS "_runtime"')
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
  it('records borrowed methods and grouped formulas without construction barriers',function()
    local ns=tq.file_namespace('builtin_formula_input')
    ns.Item=tq.dimension(tq.Number)
    local Item=ns.Item.with_namespace(ns)
    Item:declare('id',tq.Number,{inverse=true})
    Item:declare('amount',tq.Number)
    require('spec.saved_support').bind(Item,{'id','amount'},'formula_items',{{id=1,amount=5}})
    local before=native.transport_totals().construction_barriers
    local output,grouped,classified,built=native.construction_scope(function()
      local amount=Item.amount
      local gt=amount.gt
      local condition=gt(amount,0)
      local choose=condition.choose
      local classified=choose(condition,'positive','other')
      local sum=amount.sum
      local total=sum(amount,{by=Item.id})
      local out=Item.with_namespace(tq.file_namespace('classification'))
      out.kind=classified
      local literal=Item.id.literal
      local built=literal(Item.id,'builder')
      out.label=built
      local grouped=tq.defined(total).with_namespace(tq.file_namespace('grouped_amount'))
      grouped.total=total
      return out,grouped,classified,built
    end)
    expect.equal(native.transport_totals().construction_barriers,before)
    expect.equal(tq.type_of(classified),tq.type_of('positive')|tq.type_of('other'))
    expect.equal(tq.type_of(built),tq.type_of('builder'))
    expect.contains(tq.compile_sql(output),'CASE')
    expect.contains(tq.compile_sql(grouped),'GROUP BY')
  end)
  it('keeps the row source and false and null in ordered symbolic cases',function()
    local ns=tq.file_namespace('case_rows')
    ns.Row=tq.dimension(tq.Number)
    local Row=ns.Row.with_namespace(ns)
    Row:declare('id',tq.Number,{inverse=true})
    Row:declare('amount',tq.Number)
    require('spec.saved_support').bind(Row,{'id','amount'},'case_rows',{{id=1,amount=5}})
    local before=native.transport_totals().construction_barriers
    local out=native.construction_scope(function()
      local result=Row.with_namespace(tq.file_namespace('case_output'))
      result.flag=Row:case{{true,false},default=true}
      result.absent=Row:case{{true,nil},default=1}
      result.amount=Row:case{{false,0},{Row.amount:gt(0),Row.amount},default=nil}
      result.certain=Row:case{{true,Row.amount},default=0}
      return result
    end)
    expect.equal(native.transport_totals().construction_barriers,before)
    local compiled=tq.compile(out)
    local fields={}
    for _,column in ipairs(compiled.inspection.columns) do fields[column.name]=column end
    expect.equal(fields.flag.type.name,'false')
    expect.truthy(fields.absent.nullable)
    expect.truthy(fields.amount.nullable)
    expect.falsy(fields.certain.nullable)
    expect.contains(compiled.sql,'CASE')
    expect.falsy(compiled.sql:find('JOIN',1,true))
    expect.raises('case condition must be a set or Bool metric',function() return Row:case{{Row.amount,'invalid'}} end)
  end)
  it('shows the narrowed optional metric for its defined facts',function()
    local schema=tq.file_namespace('optional_source')
    schema.Item=tq.dimension(tq.Number)
    local Item=schema.Item.with_namespace(schema)
    Item:declare('id',tq.Number,{inverse=true})
    Item:declare('optional',tq.String|nil)
    require('spec.saved_support').bind(Item,{'id','optional'},'optional_items',{{id=1,optional='present'},{id=2}})
    local before=native.transport_totals().construction_barriers
    local selected=native.construction_scope(function()
      return tq.defined(Item.optional).with_namespace(schema:only{'optional'})
    end)
    expect.equal(native.transport_totals().construction_barriers,before)
    local result=tq.compile(selected)
    expect.equal(#result.inspection.columns,1)
    local optional=result.inspection.columns[1]
    expect.equal(optional.name,'optional')
    expect.equal(optional.type.name,'String')
    expect.falsy(optional.nullable)
    expect.contains(result.sql,'IS NOT NULL')
    expect.equal(tq.type_of(Item.optional),tq.String|nil)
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
  -- 5.1 disposition: looks up catalogue data in Rust and preserves false values.
  -- Saved catalog SQL behavior is active in declarations_api; removed data-read,
  -- p:values or inferred-from-rows constructors are not a second public API.

end)
