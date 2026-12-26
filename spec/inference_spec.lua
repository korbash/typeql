local expect = require('spec.support')
local tq = require('typeql')

tq.use("SetDomains")
tq.use("ManagerObservation")
tq.use("AppliedDomains")
tq.use('InferenceNominalCasts')
tq.use("InferenceLiteralPaths")

describe('Automatic formula nullability', function()

  it('requires nominal proof for casts and for explicit facts', function()
    local ns=tq.namespace('InferenceNominalCasts')
    ns.Code=tq.dimension{key = tq.Integer}
    ns.Other=tq.dimension{key = tq.Integer}
    ns.Row=tq.dimension{key = tq.Integer}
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
    local Rows = tq.dimension{key = tq.Integer}
    ns.Rows = Rows
    local Row = Rows:with_namespace(ns)
    Row.identifier = Row.id.key[1]
    Row:declare('at', tq.Time | nil)
    local t = '2024-01-01T00:00:00Z'
    local other = '2024-01-02T00:00:00Z'
    local Instant = tq.value(tq.Time, t) | tq.Empty
    local Other = tq.value(tq.Time, other) | tq.Empty
    local fixed = Row.id.key[1]:literal(t, Instant)
    local alternative = Row.id.key[1]:literal(other, Other)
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

-- Only a nullable value can select the non-integer arm of :is():choose(1.5, 1).
describe('Applied metric domains', function()
  it('keeps Bot formulas nullable on a User even after testing the same body', function()
    local ns = tq.namespace('AppliedDomains')
    ns.User = tq.dimension{key = tq.Integer}
    ns.Bot = tq.dimension(ns.User)
    ns.Deal = tq.dimension{key = tq.Integer}
    local User = ns.User:with_namespace(ns)
    local Bot = ns.Bot:with_namespace(ns)
    local Deal = ns.Deal:with_namespace(ns)
    User:declare('identifier', tq.Integer)
    User.full = User.identifier
    User.pair = tq.tuple{code = User.identifier, day = User.identifier + 1}
    Bot.partial = User.identifier
    Bot.partial_code = User.pair.code
    Deal:declare('buyer', ns.User)
    Deal:declare('seller', ns.User)
    local buyer = Deal.buyer
    local function nullable(test, value)
      expect.raises_exact('as_type cannot prove Integer; use a conversion or rounding operation', function()
        local result = Deal:case{{test, value}, default = 1}
        return result:is():choose(1.5, 1):as_type(tq.Integer)
      end)
    end
    nullable(buyer.full:eq(1), buyer.partial)
    nullable(buyer.pair.code:eq(1), buyer.partial_code)
    nullable(buyer.full:eq(1), Deal.seller.partial)
  end)

  it('distinguishes a partial formula on a set from its total body', function()
    local ns = tq.namespace('SetDomains')
    ns.User = tq.dimension{key = tq.Integer}
    ns.Bot = tq.dimension(ns.User)
    local User = ns.User:with_namespace(ns)
    User:declare('identifier', tq.Integer)
    ns.Bot:with_namespace(ns).partial = User.identifier
    ns.Outside = User:filter(User.partial:is())
    expect.raises_exact('as_type cannot prove String; use a conversion or rounding operation', function()
      return ns.Outside.identifier:as_type(tq.String)
    end)
    ns.One = User:filter(User.identifier:eq(1))
    expect.raises_exact('as_type cannot prove Integer; use a conversion or rounding operation', function()
      return ns.One.partial:is():choose(1.5, 1):as_type(tq.Integer)
    end)
    -- A total read on the subset still has the declared Integer result.
    ns.Bot.partial:is():choose(1.5, 1):as_type(tq.Integer)
  end)

  it('observing a manager email says nothing about the user email', function()
    local ns = tq.namespace('ManagerObservation')
    ns.User = tq.dimension{key = tq.Integer}
    local User = ns.User:with_namespace(ns)
    User:declare('manager', ns.User)
    User:declare('email', tq.String | nil)
    ns.WithManagerEmail = User:filter(User.manager.email:is_not())
    expect.raises_exact('as_type cannot prove Integer; use a conversion or rounding operation', function()
      return ns.WithManagerEmail.email:is():choose(1.5, 1):as_type(tq.Integer)
    end)
    ns.WithEmail = User:filter(User.email:is_not())
    ns.WithEmail.email:is():choose(1.5, 1):as_type(tq.Integer)
  end)
end)
