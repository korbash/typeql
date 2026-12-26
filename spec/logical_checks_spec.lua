local tq=require('typeql')
local symbolic=require('typeql.dimensions.core')
local expect=require('spec.support')
local ns=tq.namespace('LogicalChecks')
tq.use(ns)
describe('Logical membership checks',function()
  local function input(name)
    ns[name]=tq.dimension{key = tq.Integer}
    local Input=ns[name]
    Input:with_namespace(ns):declare('value',tq.Number| nil)
    return Input
  end
  it('constructs symbolic membership and keeps retired module names absent',function()
    local Input=input('Input')
    Input:with_namespace(ns):declare('flag',tq.Bool| nil)
    expect.raises_exact('tq.contains is not part of the API',function() local absent=tq.contains end)
    local classification=Input.value:is(tq.Number):choose(Input.flag,false)
    expect.truthy(symbolic.is_expr(classification))
    Input:with_namespace(ns).classification=classification
  end)
  it('constructs the complement as a symbolic choice',function()
    local Input=input('ComplementInput')
    local complement=Input.value:is_not(tq.Number):choose(false,true)
    expect.truthy(symbolic.is_expr(complement))
    Input:with_namespace(ns).complement=complement
  end)
end)
