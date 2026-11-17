local expect = require('spec.native_support')
local tq = require('typeql')

tq.use('InferenceConditional')
tq.use('InferenceCoalesce')

describe('Automatic formula nullability', function()
  it.skip('keeps conditional branches and null guards without dropping false zero or empty text',"step 4: 4.4 retained behavior requires target declaration API",function()
    local ns=tq.namespace('InferenceConditional')
    ns.ConditionalRow=tq.dimension(tq.Number)
    local Row=ns.ConditionalRow
    ns.conditional_amount=tq.metric(Row,tq.Number| nil)
    ns.conditional_flag=tq.metric(Row,tq.Bool| nil)
    ns.conditional_text=tq.metric(Row,tq.String| nil)
    ns.conditional_null=tq.metric(Row,tq.type_of(nil))
    expect.equal(tq.type_of(Row.conditional_amount:is_not():choose(Row.conditional_amount,0)),tq.Number)
    expect.equal(tq.type_of(Row.conditional_amount:is_not():choose(Row.conditional_amount,0)),tq.Number)
    expect.equal(tq.type_of(Row.conditional_amount:is():choose(0,Row.conditional_amount)),tq.Number)
    expect.equal(tq.type_of(Row.conditional_flag:choose(Row.conditional_amount,nil)),tq.Number| nil)
    expect.equal(tq.type_of(Row.conditional_flag:choose(false,Row.conditional_flag)),tq.Bool| nil)
    expect.equal(tq.type_of(Row.conditional_flag:choose('',Row.conditional_text)),tq.String| nil)
    expect.truthy(require('typeql.dimensions.core').check_literal(tq.type_of(Row.conditional_null:choose(Row.conditional_amount,0)),0))
    expect.truthy(require('typeql.dimensions.core').check_literal(tq.type_of(Row.conditional_null:choose(Row.conditional_flag,false)),false))
    expect.truthy(require('typeql.dimensions.core').check_literal(tq.type_of(Row.conditional_null:choose(Row.conditional_text,'')),''))
  end)
  it.skip('selects the else branch for a pure Null CHOOSE receiver',"step 5: pure Null receiver DTO materialization missing SDK definition", function()
    local p=tq.project()
    local Row=p:dimension('NullConditionalInput',tq.Number)
    p:metric(Row,'missing',tq.type_of(nil))
    expect.truthy(require('typeql.dimensions.core').check_literal(tq.type_of(Row.missing:choose(1,0)),0))
    expect.falsy(require('typeql.dimensions.core').check_literal(tq.type_of(Row.missing:choose(1,0)),1))
    expect.truthy(require('typeql.dimensions.core').check_literal(tq.type_of(Row.missing:choose(true,false)),false))
    expect.truthy(require('typeql.dimensions.core').check_literal(tq.type_of(Row.missing:choose('missing','')),''))
  end)
  it.skip('uses ordered coalesce fallbacks without treating false zero or empty text as missing',"step 4: 4.4 retained behavior requires target declaration API",function()
    local ns=tq.namespace('InferenceCoalesce')
    ns.CoalesceRow=tq.dimension(tq.Number)
    local Row=ns.CoalesceRow
    ns.coalesce_amount=tq.metric(Row,tq.Number| nil)
    ns.coalesce_flag=tq.metric(Row,tq.Bool| nil)
    ns.coalesce_text=tq.metric(Row,tq.String| nil)
    ns.coalesce_missing=tq.metric(Row,tq.type_of(nil))
    expect.equal(tq.type_of(Row.coalesce_amount:coalesce(0)),tq.Number)
    expect.equal(tq.type_of(Row.coalesce_flag:coalesce(false)),tq.Bool)
    expect.equal(tq.type_of(Row.coalesce_text:coalesce('')),tq.String)
    expect.equal(tq.type_of(Row.coalesce_amount:coalesce(nil)),tq.Number| nil)
    expect.equal(tq.type_of(Row.coalesce_amount:coalesce(0,1)),tq.Number)
    expect.truthy(require('typeql.dimensions.core').check_literal(tq.type_of(Row.coalesce_missing:coalesce(0)),0))
    expect.truthy(require('typeql.dimensions.core').check_literal(tq.type_of(Row.coalesce_missing:coalesce(false)),false))
    expect.truthy(require('typeql.dimensions.core').check_literal(tq.type_of(Row.coalesce_missing:coalesce('')),''))
  end)
  it.skip('preserves missing referenced identities without a primitive cast',"step 5: transient native definition is unavailable through saved facade restoration; restore owned Cell/Name DTO projection", function()
    local p = tq.project()
    local entity = p:dimension { name = 'OptionalIdentity', identity = tq.String }
    local rows = p:dimension { name = 'OptionalIdentityRows', metrics = {
      reference = tq.returns(entity | nil),
    } }
    expect.equal(tq.type_of(rows.reference.id), tq.String | nil)
    local view = rows:assign { key = rows.reference.id }
    expect.equal(tq.type_of(view.key), tq.String | nil)
  end)

  it.skip('uses identity carrier types in aggregate lookups and record projections',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection", function()
    local p = tq.project()
    local calendar = p:dimension { name = 'IdentityCalendar', identity = tq.Day }
    local rows = p:catalog { name = 'IdentityDates', metrics = {
      day = tq.returns(tq.Day), amount = tq.returns(tq.Number),
    }, rows = { {day='2026-01-01',amount=4} } }
    expect.equal(tq.type_of(calendar.id), tq.Day)
    local total = rows.amount:sum { by = rows.day }
    expect.equal(tq.type_of(total:at(calendar.id)), tq.Number)
    local key = tq.product { source = tq.String, code = tq.String }
    local event = p:dimension { name = 'IdentityEvent', identity = key }
    expect.equal(tq.type_of(event.id.source), tq.String)
    local read = p:derive { name = 'IdentityProjection', metrics = { code = event.id.code } }
    expect.equal(tq.type_of(read.code), tq.String)
  end)

  it.skip('keeps inferred literal types in derived fields and reverse bindings',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection", function()
    local p = tq.project()
    local status = p:dimension { name = 'LiteralStatus', one_of = { 'open', 'closed' } }
    local item = p:dimension { name = 'LiteralItem', identity = tq.String,
      metrics = { status = tq.returns(status) } }
    local raw = p:derive { name = 'LiteralStorage', metrics = {
      id = item.id, payload = item.status,
    } }:materialized_as { database = 'demo', table = 'items' }
    local fixed = raw.id:literal('open')
    expect.truthy(tq.is_subtype(tq.type_of(fixed), status))
    expect.raises('incompatible type for id', function()
      item:from(raw, function(input) return { id = input.id:literal(7), status = input.id:literal('open') } end)
    end)
    local rows = raw:assign { status = fixed }
    expect.truthy(tq.is_subtype(tq.type_of(rows.status), status))
    item:from(raw, function(input) return input:assign { status = input.id:literal('open') } end)
    expect.contains(p:compile_sql(item), "'open'")
    expect.equal(tq.type_of(raw.id:literal(nil)), tq.type_of(nil))
  end)

  it.skip('infers declared formula metrics and retains explicit source contracts',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection", function()
    local p = tq.project()
    local rows = p:dimension { name = 'FormulaSource', metrics = {
      amount = tq.returns(tq.Number | nil),
    } }
    local doubled = p:metric(rows, 'doubled', function(row) return row.amount * 2 end)
    expect.equal(tq.type_of(doubled(rows)), tq.Number | nil)
    local present = p:metric(rows, 'present', { doc = 'Defined amount.',
      formula = function(row) return row.amount:is_not():choose(row.amount, 0) end })
    expect.equal(tq.type_of(present(rows)), tq.Number)
    local entity = p:dimension { name = 'FormulaEntity', identity = tq.String }
    local required = p:metric(entity, 'source_flag', tq.Bool)
    expect.equal(tq.type_of(required(entity)), tq.Bool)
    expect.raises('source metric requires', function() p:metric(rows, 'unknown', {}) end)
    expect.raises('incompatible result type', function()
      p:metric(rows, 'wrong', tq.String, function(row) return row.amount end)
    end)
  end)

  it.skip('infers nominal participants through membership guards without casts',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection", function()
    local p = tq.project()
    local person = p:dimension { name = 'GuardPerson', identity = tq.String,
      metrics = { label = tq.returns(tq.String) } }
    local machine = p:dimension { name = 'GuardMachine', one_of = { 'machine' } }
    local participant = p:dimension { name = 'GuardParticipant', one_of = { person, machine } }
    local rows = p:dimension { name = 'ParticipantRows', metrics = {
      actor = tq.returns(participant), flag = tq.returns(tq.Bool),
    } }
    expect.equal(tq.type_of(rows.flag:choose(rows.actor, rows.actor:literal('machine', machine))), participant)
    local people = rows:filter(rows.actor:is(person))
    expect.truthy(tq.is_subtype(tq.type_of(people.actor), person))
    expect.equal(tq.type_of(people.actor.label), tq.String)
    expect.equal(tq.type_of(rows.actor:is(machine):choose(rows.actor, nil)), machine | nil)
    expect.equal(tq.type_of(rows:filter(rows.actor:is(machine):coalesce(false):not_()).actor), person)
    expect.equal(tq.type_of(rows:filter(rows.actor:is(person)).actor.label), tq.String)
  end)

  it.skip('narrows closed codes through equality filters combined with decoder hints',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection", function()
    local p = tq.project()
    local codes = p:dimension { name = 'ClosedCodes', one_of = { 'open', 'closed' } }
    local rows = p:dimension { name = 'CodedRows', metrics = {
      status = tq.returns(codes), detail = tq.returns(tq.String | nil),
    } }
    local selected = rows:filter(rows.status:eq('open')
      :semantic_subtype(rows.detail, tq.String, {preserve_null=false}))
    expect.equal(tq.type_of(selected.status), tq.type_of(rows.status:literal('open')))
    expect.equal(tq.type_of(rows.status), codes)
  end)

  it.skip('narrows guarded values without changing the source contract',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection", function()
    local p = tq.project()
    local rows = p:dimension { name = 'GuardedRows', metrics = {
      value = tq.returns(tq.Number | nil), other = tq.returns(tq.Number),
      flag = tq.returns(tq.Bool | nil),
    } }
    expect.equal(tq.type_of(rows.value:is_not():choose(rows.value, 0)), tq.Number)
    expect.equal(tq.type_of(rows.value:is():choose(0, rows.value)), tq.Number)
    expect.equal(tq.type_of(rows.value:gt(0):choose(rows.value * 2, 0)), tq.Number)
    expect.equal(tq.type_of(rows.flag:choose(rows.other, rows.value)), tq.Number | nil)
    expect.equal(tq.type_of(rows.value), tq.Number | nil)
    expect.equal(tq.type_of(rows.flag:choose(tq.unit, nil)), tq.Unit | nil)
    expect.truthy(rows:filter(rows.flag:choose(tq.unit, nil)))
    expect.equal(tq.type_of(rows:filter(rows.value:is_not()).value), tq.Number)
    expect.equal(tq.type_of(rows:filter(rows.value:gt(0)).value), tq.Number)
    expect.equal(tq.type_of(rows:filter(rows.value:gt(0):not_()).value), tq.Number)
    expect.equal(tq.type_of(rows.value:gt(0):choose(0, rows.value)), tq.Number | nil)
  end)

  it.skip('removes an unreachable case default only for exhaustive domains',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection", function()
    local p = tq.project()
    local side = p:dimension { name = 'ClosedSide', one_of = { 'buy', 'sell' } }
    local rows = p:dimension { name = 'MappedRows', metrics = { side = tq.returns(side) } }
    local mapped = rows.side:case{{'buy','site'},{'sell','user'},default=nil}
    expect.falsy(require('typeql.dimensions.core').check_literal(tq.type_of(mapped), nil))
    expect.truthy(require('typeql.dimensions.core').check_literal(tq.type_of(mapped), 'site'))
    expect.truthy(require('typeql.dimensions.core').check_literal(tq.type_of(mapped), 'user'))
    expect.truthy(require('typeql.dimensions.core').check_literal(tq.type_of(rows.side:case{{'buy','site'},default=nil}), nil))
    expect.truthy(require('typeql.dimensions.core').check_literal(tq.type_of(rows.side:case{{'buy',nil},{'sell','user'},default=nil}), nil))
  end)

  it.skip('preserves explicit nominal targets and their optional properties',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection", function()
    local p = tq.project()
    local code = p:dimension { name = 'SourceCode', identity = tq.String }
    local mechanic = p:dimension { name = 'RewardCode', identity = tq.String, metrics = { bonus = tq.returns(tq.Number | nil) } }
    local rows = p:dimension { name = 'RewardRows', metrics = {
      code = tq.returns(code), flag = tq.returns(tq.Bool | nil),
    } }
    expect.equal(tq.type_of(rows.code:eq('A'):choose(rows.code, nil)), code | nil)
    expect.equal(tq.type_of(rows.code:eq('A'):choose(nil, rows.code)), code | nil)
    local target = rows.code:as_type(mechanic)
    local link = rows.flag:choose(target, nil)
    expect.equal(tq.type_of(link), mechanic | nil)
    expect.equal(tq.type_of(link.bonus), tq.Number | nil)
    local view = rows:assign { record = tq.tuple { code = rows.code, flag = rows.flag } }
    local nested = view.flag:choose(view.record.code:as_type(mechanic), nil)
    expect.equal(tq.type_of(nested), mechanic | nil)
    expect.equal(tq.type_of(nested.bonus), tq.Number | nil)
  end)

  it.skip('uses correlated source variants through row unions and product projections',"step 5: native declaration/project publication cannot resolve its saved symbolic reference; restore owned construction and reference projection", function()
    local p = tq.project()
    local direction = p:dimension { name = 'Direction', one_of = { 'in', 'out' } }
    local money = tq.product { amount = tq.Number, currency = tq.String }
    local optional = tq.product { amount = tq.Number | nil, currency = tq.String | nil }
    local empty = tq.product { amount = tq.type_of(nil), currency = tq.type_of(nil) }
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
    local complete = rows.left.amount:is_not():and_(rows.left.currency:is_not())
    expect.equal(tq.type_of(complete:choose(rows.left.amount, rows.right.amount)), tq.Number)
    expect.equal(tq.type_of(complete:choose(rows.left.currency, rows.right.currency)), tq.String)
    expect.equal(tq.type_of(B.left.amount), tq.Number | nil)
    local wrapped = B:assign { left = tq.tuple { amount = B.left.amount, currency = B.left.currency } }
    local wrapped_has = wrapped.left.amount:is_not():and_(wrapped.left.currency:is_not())
    expect.equal(tq.type_of(wrapped_has:choose(wrapped.left.amount, wrapped.right.amount)), tq.Number)
    local unknown = p:dimension { name = 'UnknownSides', metrics = {
      left = tq.returns(optional), right = tq.returns(optional),
    } }
    local has = unknown.left.amount:is_not():and_(unknown.left.currency:is_not())
    expect.equal(tq.type_of(has:choose(unknown.left.amount, unknown.right.amount)), tq.Number | nil)
  end)
end)
