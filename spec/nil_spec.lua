local expect=require('spec.support')
local tq=require('typeql')
local symbolic=require('typeql.dimensions.core')
local ns=tq.namespace('NilSemantics')
tq.use(ns)
local function row(name)
  ns[name]=tq.dimension{key = tq.Integer}
  local Row=ns[name]
  local receiver=Row:with_namespace(tq.namespace('NilSemantics.'..name))
  receiver:declare('nil_amount',tq.Number|nil)
  return receiver
end
describe('Lua nil semantics',function()
  it('keeps the null fact when a check is published and applied',function()
    local A=tq.Empty|nil
    ns.OnlyNull=A
    local out=ns.OnlyNull:with_namespace(ns)
    local p=A:is()
    out.is_missing=p
    for _,check in ipairs{p,out.is_missing,p:at(nil),out.is_missing:at(nil)} do
      check:as_type(tq.True)
    end
    A:is_not():as_type(tq.False)
    out.is_missing:defined():count():as_type(tq.Integer)
  end)
  it('uses nil as the only public null spelling and as a nullable type operand',function()
    expect.raises_exact('tq.null is not part of the API',function() local absent=tq.null end)
    expect.raises_exact('tq.Null is not part of the API',function() local absent=tq.Null end)
    local nullable=tq.String|nil
    expect.truthy(symbolic.sets.is(nil|tq.String))
    expect.truthy(symbolic.sets.is(nullable))
  end)
  it('preserves first middle and trailing nil operands and distinguishes omitted arguments',function()
    ns.NilRow=tq.dimension{key = tq.Integer}
    local Row=ns.NilRow
    expect.raises_exact('source metric requires a declared result dimension',function() return Row:with_namespace(ns):declare('omitted') end)
    Row:with_namespace(ns):declare('nil_amount',tq.Number|nil)
    Row:with_namespace(ns):declare('nil_flag',tq.Bool|nil)
    Row:with_namespace(ns):declare('nil_text',tq.String|nil)
    Row:with_namespace(ns).always_nil=nil
    for _,value in ipairs{
      Row.nil_amount:coalesce(nil,0,nil),Row.nil_amount:coalesce(nil,nil,0),
      Row.nil_flag:choose(nil,false),Row.nil_flag:choose(false,nil),
      Row.nil_flag:choose(0,nil),Row.nil_flag:choose(nil,''),
    } do expect.truthy(symbolic.is_expr(value)) end
    for _,pair in ipairs{tq.tuple(nil,Row.nil_amount),tq.tuple(Row.nil_amount,nil)} do
      expect.truthy(symbolic.is_expr(pair))
    end
    expect.raises_exact('choose expects two arguments',function() return Row.nil_flag:choose(0) end)
  end)
  it('treats nil named options as absent',function()
    local Row=row('NilOptionsRow')
    local a=Row.nil_amount:sum{}
    local b=Row.nil_amount:sum{by=nil,suffix=nil,default=nil,format=nil}
    expect.truthy(symbolic.is_expr(a));expect.truthy(symbolic.is_expr(b))
  end)
  it('rejects only literal nil equality comparisons through the Rust semantic path',function()
    local Row=row('NilEqualityRow')
    expect.raises_exact('comparison with literal nil is unsupported; use x:is()',function() return Row.nil_amount:eq(nil) end)
    expect.raises_exact('comparison with literal nil is unsupported; use x:is_not()',function() return Row.nil_amount:ne(nil) end)
    expect.raises_exact('missing comparison operand',function() return Row.nil_amount:eq() end)
  end)
end)
