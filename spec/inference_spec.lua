local expect = require('spec.native_support')
local tq = require('typeql')

tq.use('InferenceNominalCasts')

describe('Automatic formula nullability', function()

  it('requires nominal proof for casts and for explicit facts', function()
    local ns=tq.namespace('InferenceNominalCasts')
    ns.Code=tq.dimension(tq.String)
    ns.Other=tq.dimension(tq.String)
    ns.Row=tq.dimension(tq.Number)
    local Code, Other = ns.Code, ns.Other
    local Row=ns.Row.with_namespace(ns)
    Row:declare('code',Code)
    expect.raises('as_type cannot prove',function() return Row.code:as_type(Other) end)
    expect.raises('invalid literal for Code',function() return tq.value(Code,'A') end)
  end)
end)
