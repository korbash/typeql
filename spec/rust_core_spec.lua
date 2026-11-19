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
  local path=debug.getinfo(1,'S').source:sub(2)
  local definitions=require('typeql.runtime.definitions')
  local function snapshot(name,value)
    local output,callables=definitions.module_output(value,name)
    native.request{operation='storage',method='module_save',name=name,path=path,output=output,
      callables=callables,requires=json.array(),conservative=json.array()}
  end
  local function restored(name)
    local output=native.request{operation='storage',method='module_get',name=name,path=path}.output
    return definitions.module_result(output)
  end
  it('keeps false, Null, empty arrays and transport errors distinct',function()
    local body={kind='Container',value={id=1,entries=json.array{{{String='flag'},{kind='Scalar',value=false}}}}}
    local result=native.request{operation='storage',method='module_save',name='spec_transport_markers',path=path,
      output=body,callables=json.object(),requires=json.array(),conservative=json.array()}
    expect.equal(result.value.entries[1][2].value,false)
    expect.equal(native.request{operation='storage',method='syntax_state',path=path}.errors[1],nil)
    expect.equal(json.encode(json.array()),'[]');expect.equal(json.encode(json.object()),'{}')
    expect.equal(native.request{operation='storage',method='module_callable',key={module='spec_transport_markers',selector='absent'}},json.null)
    local plain=setmetatable({operation='storage',method='syntax_state',path=path},{__index=function() error('transport executed a metamethod') end})
    expect.truthy(native.request(plain))
    local cyclic={};cyclic.self=cyclic
    local ok,message=pcall(native.request,{operation='storage',method='syntax_state',path=path,extra=cyclic})
    expect.equal(ok,false);expect.contains(message,'cyclic')
    ok=pcall(native.request,{operation='storage',method='syntax_state',path=path,extra={callback=function() end}})
    expect.equal(ok,false)
  end)
  it('snapshots module returns before the caller mutates its Lua tables',function()
    local value={nested={name='original'}}
    snapshot('spec_transport_snapshot',value)
    value.nested.name='changed'
    expect.equal(restored('spec_transport_snapshot').nested.name,'original')
  end)
  it('grows the Lua stack for deeply nested native input and output',function()
    local value={leaf='preserved'}
    for _=1,25 do value={child=value} end
    snapshot('spec_transport_depth',value)
    value=restored('spec_transport_depth')
    for _=1,25 do value=value.child end
    expect.equal(value.leaf,'preserved')
  end)
  it('gives a type alias a distinct name without changing its semantic type',function()
    local S=require('typeql.dimensions.set')
    local nullable=S.union(S.Number,S.Null)
    local key=S.state(nullable).key
    local named=S.alias(nullable,'NullableNumber')
    local anonymous=nullable
    expect.equal(S.state(named).name,'NullableNumber')
    expect.equal(S.state(anonymous).name,nil)
    expect.equal(S.state(named).key,S.state(anonymous).key)
    expect.truthy(S.equal(named,anonymous))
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
  end)

  it('uses named literal unions as declared metric result dimensions',function()
    local S=require('typeql.dimensions.set')
    local ns=tq.file_namespace('literal_union')
    local a,b,c=S.literal('a',S.String),S.literal('b',S.String),S.literal('c',S.String)
    ns.Pair=a|b
    ns.Input=tq.dimension()
    local Input=ns.Input.with_namespace(ns)
    Input:declare('expanded',ns.Pair|c)
    Input:declare('distinct',a|c)
    expect.truthy(tq.is_metric(Input.expanded))
    expect.truthy(tq.is_metric(Input.distinct))
  end)
  -- 5.1 disposition: looks up catalogue data in Rust and preserves false values.
  -- Saved catalog SQL behavior is active in declarations_api; removed data-read,
  -- p:values or inferred-from-rows constructors are not a second public API.

end)
