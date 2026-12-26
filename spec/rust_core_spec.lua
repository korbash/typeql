local tq=require('typeql')
local symbolic=require('typeql.dimensions.core')
local expect=require('spec.support')
local native=require('typeql.native')
local json=require('typeql.json')
tq.set_default_namespace(tq.file_namespace('group_keys'))

describe('Rust core boundary',function()
  it('shares one ordinary Lua function across namespace aliases',function()
    local identity=function(value) return value end
    local first,second=tq.namespace('CallableFirst'),tq.namespace('CallableSecond')
    first.one=identity;first.two=identity;second.three=identity
    expect.equal(first.one, identity)
    expect.equal(first.one, first.two)
    expect.equal(first.one, second.three)
    expect.equal(second.three(false),false)
  end)
  local path=debug.getinfo(1,'S').source:sub(2)
  local definitions=require('typeql.runtime.definitions')
  local function snapshot(name,value)
    local output,callables=definitions.module_output(value,name)
    native.request{operation='storage',method='module_save',name=name,path=path,output=output,
      callables=callables,conservative=json.array()}
  end
  local function restored(name)
    local output=native.request{operation='storage',method='module_get',name=name,path=path}.output
    return definitions.module_result(output)
  end
  it('keeps false, Null, empty arrays and transport errors distinct',function()
    local body={kind='Container',value={path=json.array(),entries=json.array{{{String='flag'},{kind='Literal',value=false}}}}}
    local result=native.request{operation='storage',method='module_save',name='spec_transport_markers',path=path,
      output=body,callables=json.object(),conservative=json.array()}
    expect.equal(result.value.entries[1][2].value,false)
    expect.equal(json.encode(json.array()),'[]');expect.equal(json.encode(json.object()),'{}')
    expect.equal(native.request{operation='storage',method='module_callable',key={module='spec_transport_markers',selector='absent'}},json.null)
    local plain=setmetatable({operation='storage',method='module_get',name='transport_probe',path=path},{__index=function() error('transport executed a metamethod') end})
    expect.truthy(native.request(plain))
    local cyclic={};cyclic.self=cyclic
    local ok,message=pcall(native.request,{operation='storage',method='module_get',name='transport_probe',path=path,extra=cyclic})
    expect.equal(ok,false);expect.equal(type(message),'table');expect.equal(tostring(message),'runtime error: cyclic Lua transport value')
    ok=pcall(native.request,{operation='storage',method='module_get',name='transport_probe',path=path,extra={callback=function() end}})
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

  it('rejects requests for a computed type and check value before transport',function()
    native.construction_scope(function()
      local metric=tq.Number:literal(3)
      local check=metric:is(tq.Number)
      local declarations=require('typeql.runtime.declarations')
      local type_reference=declarations.reference(metric)
      local check_reference=declarations.reference(check)
      declarations.flush()
      for _,query in ipairs{{method='type_of',reference=type_reference},{method='check_value',reference=check_reference}} do
        query.operation='module_graph'
        expect.transport({exchanges=0,notifications=0},function()
          local ok,failure=pcall(native.request,query)
          expect.equal(ok,false)
          expect.equal(tostring(failure),'semantic results are available only when inspecting a built model')
        end)
      end
    end)
  end)
  it('keeps the row source and false and null in ordered symbolic cases',function()
    local ns=tq.file_namespace('case_rows')
    ns.Row=tq.dimension{key = tq.Number}
    local Row=ns.Row:with_namespace(ns)
    Row.identifier = Row.id.key[1]
    Row:declare('amount',tq.Number)
    require('spec.saved_support').bind(ns.Row,Row,{'id','amount'},'case_rows',{{id=1,amount=5}})
    native.construction_scope(function()
      local result=Row:with_namespace(tq.file_namespace('case_output'))
      result.flag=Row:case{{true,false},default=true}
      result.absent=Row:case{{true,nil},default=1}
      result.amount=Row:case{{false,0},{Row.amount:gt(0),Row.amount},default=nil}
      result.certain=Row:case{{true,Row.amount},default=0}
      return result
    end)
    expect.raises_exact('case condition must be a Bool expression; use x:is(...) to test membership',function() return Row:case{{Row.amount,'invalid'}} end)
  end)

  it('uses named literal unions as declared metric result dimensions',function()
    local S=require('typeql.dimensions.set')
    local ns=tq.file_namespace('literal_union')
    local a,b,c=S.literal('a',S.String),S.literal('b',S.String),S.literal('c',S.String)
    ns.Pair=a|b
    ns.Input=tq.dimension{key = tq.Integer}
    local Input=ns.Input:with_namespace(ns)
    Input:declare('expanded',ns.Pair|c)
    Input:declare('distinct',a|c)
    expect.truthy(symbolic.is_expr(Input.expanded))
    expect.truthy(symbolic.is_expr(Input.distinct))
  end)
  it('rejects removed and malformed storage declarations without aborting subsequent ones',function()
    local ns=tq.namespace('BuilderResultValidation')
    ns.Row=tq.dimension{key = tq.Number}
    local row=ns.Row:with_namespace(ns)
    row.identifier = row.id.key[1]
    local source=tq.catalog{schema=ns.Row,rows={}}
    source.ID=row.id.key[1]
    expect.raises_exact('require_storage from expects a non-empty list of published tables',function()
      row:require_storage{from={source}}
    end)
    ns.ROWS=source
    expect.raises_exact('no method from for receiver',function()
      row:from{ns.ROWS}
    end)
    expect.raises_exact('require_storage expects an optional options table',function()
      row:require_storage({from={ns.ROWS}},function(read) return read end)
    end)
    expect.raises_exact('require_storage from expects a non-empty list of published tables',function()
      row:require_storage{from={}}
    end)
    expect.raises_exact('unknown require_storage option readable',function()
      row:require_storage{readable=true}
    end)
    expect.raises_exact('max_lag expects a non-negative integer duration in minutes or hours',function()
      row:require_storage{max_lag=5}
    end)
    row:require_storage()
    row:require_storage{from={ns.ROWS}}
    row.after=7
  end)
  -- 5.1 disposition: looks up catalogue data in Rust and preserves false values.
  -- Saved catalog SQL behavior is active in declarations_api; removed data-read,
  -- p:values or inferred-from-rows constructors are not a second public API.

end)
