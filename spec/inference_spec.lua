local expect = require('spec.support')
local tq = require('typeql')

tq.use('InferenceNominalCasts')
tq.use("InferenceLiteralPaths")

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
    expect.raises_exact("invalid literal for Code: 'A'",function() return tq.value(Code,'A') end)
  end)
end)

describe('Literal types across ordered choices', function()
  it('keeps the exact Time literal read from a case and fallback', function()
    local ns = tq.namespace('InferenceLiteralPaths')
    local Rows = tq.dimension()
    ns.Rows = Rows
    local Row = Rows:with_namespace(ns)
    Row:declare('id', tq.Integer, {inverse = true})
    Row:declare('at', tq.Time | nil)
    local t = '2024-01-01T00:00:00Z'
    local other = '2024-01-02T00:00:00Z'
    local Instant = tq.value(tq.Time, t) | tq.Empty
    local Other = tq.value(tq.Time, other) | tq.Empty
    local fixed = Row.id:literal(t, Instant)
    local alternative = Row.id:literal(other, Other)
    local narrowed = Row:case{{Row.at:is(Instant), Row.at}}
    local from_case = Row:case{{Row.at:is(Instant), Row.at}, default = fixed}
    for _, path in ipairs({
      function() return narrowed:coalesce(fixed) end,
      function() return fixed:coalesce(alternative) end,
      function() return from_case end,
    }) do
      expect.raises_exact("as_type cannot prove 2024-01-02; use a conversion or rounding operation", function()
        return path():as_type(Instant):as_type(Other)
      end)
    end
  end)
end)
