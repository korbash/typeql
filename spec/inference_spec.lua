local expect = require('spec.native_support')
local tq = require('typeql')

describe('Automatic formula nullability', function()
  it('narrows guarded values without changing the source contract', function()
    local p = tq.project()
    local rows = p:dimension { name = 'GuardedRows', metrics = {
      value = tq.returns(tq.Number | tq.Null), other = tq.returns(tq.Number),
      flag = tq.returns(tq.Bool | tq.Null),
    } }
    expect.equal(tq.type_of(rows.value:is_not_null():choose(rows.value, 0)), tq.Number)
    expect.equal(tq.type_of(rows.value:is_null():choose(0, rows.value)), tq.Number)
    expect.equal(tq.type_of(rows.value:gt(0):choose(rows.value * 2, 0)), tq.Number)
    expect.equal(tq.type_of(rows.flag:choose(rows.other, rows.value)), tq.Number | tq.Null)
    expect.equal(tq.type_of(rows.value), tq.Number | tq.Null)
    expect.equal(tq.type_of(rows.flag:choose(tq.unit, tq.null)), tq.Unit | tq.Null)
    expect.truthy(rows:filter(rows.flag:choose(tq.unit, tq.null)))
    expect.equal(tq.type_of(rows:filter(rows.value:is_not_null()).value), tq.Number)
    expect.equal(tq.type_of(rows:filter(rows.value:gt(0)).value), tq.Number)
    expect.equal(tq.type_of(rows:filter(rows.value:gt(0):not_()).value), tq.Number)
    expect.equal(tq.type_of(rows.value:gt(0):choose(0, rows.value)), tq.Number | tq.Null)
  end)

  it('removes an unreachable map default only for exhaustive domains', function()
    local p = tq.project()
    local side = p:dimension { name = 'ClosedSide', one_of = { 'buy', 'sell' } }
    local rows = p:dimension { name = 'MappedRows', metrics = { side = tq.returns(side) } }
    local mapped = rows.side:map({ buy = 'site', sell = 'user' }, { default = nil })
    expect.falsy(tq.contains(tq.type_of(mapped), nil))
    expect.truthy(tq.contains(tq.type_of(mapped), 'site'))
    expect.truthy(tq.contains(tq.type_of(mapped), 'user'))
    expect.truthy(tq.contains(tq.type_of(rows.side:map({ buy = 'site' }, { default = nil })), nil))
    expect.truthy(tq.contains(tq.type_of(rows.side:map({ buy = nil, sell = 'user' }, { default = nil })), nil))
  end)

  it('preserves explicit nominal targets and their optional properties', function()
    local p = tq.project()
    local code = p:dimension { name = 'SourceCode', identity = tq.String }
    local mechanic = p:dimension { name = 'RewardCode', identity = tq.String, metrics = { bonus = tq.returns(tq.Number | tq.Null) } }
    local rows = p:dimension { name = 'RewardRows', metrics = {
      code = tq.returns(code), flag = tq.returns(tq.Bool | tq.Null),
    } }
    expect.equal(tq.type_of(rows.code:eq('A'):choose(rows.code, nil)), code | tq.Null)
    expect.equal(tq.type_of(rows.code:eq('A'):choose(nil, rows.code)), code | tq.Null)
    local target = rows.code:as_type(mechanic)
    local link = target:where(rows.flag, nil)
    expect.equal(tq.type_of(link), mechanic | tq.Null)
    expect.equal(tq.type_of(link.bonus), tq.Number | tq.Null)
    local view = rows:assign { record = tq.tuple { code = rows.code, flag = rows.flag } }
    local nested = view.record.code:as_type(mechanic):where(view.flag, nil)
    expect.equal(tq.type_of(nested), mechanic | tq.Null)
    expect.equal(tq.type_of(nested.bonus), tq.Number | tq.Null)
  end)

  it('uses correlated source variants through row unions and product projections', function()
    local p = tq.project()
    local direction = p:dimension { name = 'Direction', one_of = { 'in', 'out' } }
    local money = tq.product { amount = tq.Number, currency = tq.String }
    local optional = tq.product { amount = tq.Number | tq.Null, currency = tq.String | tq.Null }
    local empty = tq.product { amount = tq.Null, currency = tq.Null }
    local A = p:dimension { name = 'TwoSided', metrics = {
      direction = tq.returns(direction), left = tq.returns(money), right = tq.returns(money),
    } }
    local B = p:dimension { name = 'OneSided', metrics = {
      direction = tq.returns(direction), left = tq.returns(optional), right = tq.returns(optional),
    }, variants = {
      { direction = 'in', left = money, right = empty },
      { direction = 'out', left = empty, right = money },
    } }
    local rows = tq.one_of { A, B }
    local complete = rows.left.amount:is_not_null():and_(rows.left.currency:is_not_null())
    expect.equal(tq.type_of(complete:choose(rows.left.amount, rows.right.amount)), tq.Number)
    expect.equal(tq.type_of(complete:choose(rows.left.currency, rows.right.currency)), tq.String)
    expect.equal(tq.type_of(B.left.amount), tq.Number | tq.Null)
    local wrapped = B:assign { left = tq.tuple { amount = B.left.amount, currency = B.left.currency } }
    local wrapped_has = wrapped.left.amount:is_not_null():and_(wrapped.left.currency:is_not_null())
    expect.equal(tq.type_of(wrapped_has:choose(wrapped.left.amount, wrapped.right.amount)), tq.Number)
    local unknown = p:dimension { name = 'UnknownSides', metrics = {
      left = tq.returns(optional), right = tq.returns(optional),
    } }
    local has = unknown.left.amount:is_not_null():and_(unknown.left.currency:is_not_null())
    expect.equal(tq.type_of(has:choose(unknown.left.amount, unknown.right.amount)), tq.Number | tq.Null)
  end)
end)
