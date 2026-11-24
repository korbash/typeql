local expect = require('spec.support')
local tq = require('typeql')

tq.use('InferenceNominalCasts')

describe('Automatic formula nullability', function()

  it('requires nominal proof for casts and for explicit facts', function()
    local ns=tq.namespace('InferenceNominalCasts')
    ns.Code=tq.dimension()
    ns.Other=tq.dimension()
    ns.Row=tq.dimension()
    local Code, Other = ns.Code, ns.Other
    local Row=ns.Row:with_namespace(ns)
    Row:declare('code',Code)
    expect.raises_exact('as_type cannot prove Other; use a conversion or rounding operation',function() return Row.code:as_type(Other) end)
    expect.raises_exact('invalid literal for Code: "A"',function() return tq.value(Code,'A') end)
  end)
end)
