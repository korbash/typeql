local expect=require('spec.native_support')
local tq=require('typeql')
local S=require('typeql.dimensions.set')
local ns=tq.namespace('NilSemantics')
tq.use(ns)
local function row(name)
  ns[name]=tq.dimension(tq.Number)
  local Row=ns[name]
  local receiver=Row.with_namespace(tq.namespace('NilSemantics.'..name))
  receiver:declare('nil_amount',tq.Number|nil)
  return receiver
end
describe('Lua nil semantics',function()
  it('uses nil as the only public null spelling and as a nullable type operand',function()
    expect.equal(tq.null,nil);expect.equal(tq.Null,nil)
    expect.equal(tq.type_of(nil),S.Null)
    expect.equal(tq.String|nil,S.union(tq.String,S.Null))
    expect.equal(nil|tq.String,tq.String|nil)
    expect.equal(tq.returns(tq.String|nil).returns,tq.String|nil)
    expect.equal(tq.returns(nil).returns,S.Null)
    expect.raises('requires a result dimension',function() return tq.returns() end)
  end)
  it('preserves first middle and trailing nil operands and distinguishes omitted arguments',function()
    ns.NilRow=tq.dimension(tq.Number)
    local Row=ns.NilRow
    expect.raises('requires a declared result dimension',function() return Row.with_namespace(ns):declare('omitted') end)
    Row.with_namespace(ns):declare('nil_amount',tq.Number|nil)
    Row.with_namespace(ns):declare('nil_flag',tq.Bool|nil)
    Row.with_namespace(ns):declare('nil_text',tq.String|nil)
    Row.with_namespace(ns).always_nil=nil
    expect.equal(tq.type_of(Row.always_nil),S.Null)
    for _,value in ipairs{
      Row.nil_amount:coalesce(nil,0,nil),Row.nil_amount:coalesce(nil,nil,0),
      Row.nil_flag:choose(nil,false),Row.nil_flag:choose(false,nil),
      Row.nil_flag:choose(0,nil),Row.nil_flag:choose(nil,''),
    } do expect.truthy(tq.is_metric(value)) end
    expect.equal(tq.type_of(Row.nil_amount:coalesce(nil,0,nil)),tq.Number)
    expect.equal(tq.type_of(Row.nil_flag:coalesce(nil,false,nil)),tq.Bool)
    expect.equal(tq.type_of(Row.nil_text:coalesce(nil,'',nil)),tq.String)
    expect.equal(tq.type_of(Row.nil_flag:choose(nil,false)),tq.False|nil)
    expect.equal(tq.type_of(Row.nil_flag:choose(false,nil)),tq.False|nil)
    expect.truthy(require('typeql.dimensions.core').check_literal(tq.type_of(Row.nil_amount:round(nil)),nil))
    expect.truthy(require('typeql.namespaces').semantic_id(Row.nil_amount:round())~=require('typeql.namespaces').semantic_id(Row.nil_amount:round(nil)))
    for _,pair in ipairs{tq.pair(nil,Row.nil_amount),tq.pair(Row.nil_amount,nil),tq.tuple(nil,Row.nil_amount),tq.tuple(Row.nil_amount,nil)} do
      local shape=S.state(tq.type_of(pair));expect.equal(shape.tag,'product')
    end
    local a=Row.nil_amount:coalesce()
    local b=Row.nil_amount:coalesce(nil)
    expect.truthy(require('typeql.namespaces').semantic_id(a)~=require('typeql.namespaces').semantic_id(b))
    expect.raises('two arguments',function() return Row.nil_flag:choose(0) end)
    expect.equal(tq.type_of(Row.nil_flag:choose(0,nil)),tq.type_of(0)|nil)
  end)
  it('keeps nil named options and record fields structurally absent',function()
    local Row=row('NilOptionsRow')
    local record=tq.tuple{absent=nil,zero=Row.nil_amount:coalesce(0),flag=false,text=''}
    local shape=S.state(tq.type_of(record));expect.equal(#shape.fields,3)
    local fields={}
    for _,field in ipairs(shape.fields) do expect.truthy(field.name~='absent');fields[field.name]=field end
    expect.equal(fields.absent,nil)
    expect.truthy(fields.zero and fields.flag and fields.text)
    local a=Row.nil_amount:sum{}
    local b=Row.nil_amount:sum{by=nil,suffix=nil,default=nil,format=nil}
    expect.equal(require('typeql.namespaces').semantic_id(a),require('typeql.namespaces').semantic_id(b))
  end)
  it('rejects only literal nil equality comparisons through the Rust semantic path',function()
    local Row=row('NilEqualityRow')
    expect.raises('x:is()',function() return Row.nil_amount:eq(nil) end)
    expect.raises('x:is_not()',function() return Row.nil_amount:ne(nil) end)
    expect.raises('missing comparison operand',function() return Row.nil_amount:eq() end)
    expect.equal(tq.type_of(Row.nil_amount:eq(Row.nil_amount)),tq.Bool|nil)
    expect.equal(tq.type_of(Row.nil_amount:ne(Row.nil_amount)),tq.Bool|nil)
  end)
end)
