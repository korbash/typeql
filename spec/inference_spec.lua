local expect = require('spec.native_support')
local tq = require('typeql')

tq.use('InferenceConditional')
tq.use('InferenceCoalesce')
tq.use('NullConditionalInput')
tq.use('ReferenceTypeSpec')

describe('Automatic formula nullability', function()
  it('keeps conditional branches and null guards without dropping false zero or empty text',function()
    local ns=tq.namespace('InferenceConditional')
    ns.ConditionalRow=tq.dimension(tq.Number)
    local Row=ns.ConditionalRow
    Row.with_namespace(ns):declare('conditional_amount',tq.Number| nil)
    Row.with_namespace(ns):declare('conditional_flag',tq.Bool| nil)
    Row.with_namespace(ns):declare('conditional_text',tq.String| nil)
    Row.with_namespace(ns):declare('conditional_null',tq.type_of(nil))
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
  it('selects the else branch for a pure Null CHOOSE receiver',function()
    local ns=tq.namespace('NullConditionalInput')
    ns.Row=tq.dimension(tq.Number)
    local Row=ns.Row
    Row.with_namespace(ns):declare('null_input',tq.type_of(nil))
    expect.truthy(require('typeql.dimensions.core').check_literal(tq.type_of(Row.null_input:choose(1,0)),0))
    expect.falsy(require('typeql.dimensions.core').check_literal(tq.type_of(Row.null_input:choose(1,0)),1))
    expect.truthy(require('typeql.dimensions.core').check_literal(tq.type_of(Row.null_input:choose(true,false)),false))
    expect.truthy(require('typeql.dimensions.core').check_literal(tq.type_of(Row.null_input:choose('missing','')),''))
  end)
  it('uses ordered coalesce fallbacks without treating false zero or empty text as missing',function()
    local ns=tq.namespace('InferenceCoalesce')
    ns.CoalesceRow=tq.dimension(tq.Number)
    local Row=ns.CoalesceRow
    Row.with_namespace(ns):declare('coalesce_amount',tq.Number| nil)
    Row.with_namespace(ns):declare('coalesce_flag',tq.Bool| nil)
    Row.with_namespace(ns):declare('coalesce_text',tq.String| nil)
    Row.with_namespace(ns):declare('coalesce_missing',tq.type_of(nil))
    expect.equal(tq.type_of(Row.coalesce_amount:coalesce(0)),tq.Number)
    expect.equal(tq.type_of(Row.coalesce_flag:coalesce(false)),tq.Bool)
    expect.equal(tq.type_of(Row.coalesce_text:coalesce('')),tq.String)
    expect.equal(tq.type_of(Row.coalesce_amount:coalesce(nil)),tq.Number| nil)
    expect.equal(tq.type_of(Row.coalesce_amount:coalesce(0,1)),tq.Number)
    expect.truthy(require('typeql.dimensions.core').check_literal(tq.type_of(Row.coalesce_missing:coalesce(0)),0))
    expect.truthy(require('typeql.dimensions.core').check_literal(tq.type_of(Row.coalesce_missing:coalesce(false)),false))
    expect.truthy(require('typeql.dimensions.core').check_literal(tq.type_of(Row.coalesce_missing:coalesce('')),''))
  end)
  it('infers optional explicitly declared keys through relation navigation',function()
    local ns=tq.namespace('ReferenceTypeSpec')
    ns.Entity=tq.dimension(tq.String)
    ns.Row=tq.dimension(tq.Number)
    local Entity=ns.Entity.with_namespace(ns)
    Entity:declare('id',tq.String,{inverse=true})
    local Row=ns.Row.with_namespace(ns)
    Row:declare('reference',ns.Entity|nil)
    local key=Row.reference.id
    expect.equal(tq.type_of(key),tq.String|nil)
    Row.key=key
    expect.equal(tq.type_of(Row.key),tq.String|nil)
  end)

  it('uses declared identity types in aggregate lookups and product projections',function()
    local ns=tq.file_namespace('identity_types')
    ns.Calendar=tq.dimension(tq.Day)
    ns.Event=tq.dimension(tq.Number)
    local Calendar=ns.Calendar.with_namespace(ns)
    Calendar:declare('day',tq.Day,{inverse=true})
    local Event=ns.Event.with_namespace(ns)
    Event:declare('key',tq.product{source=tq.String,code=tq.String},{inverse=true})
    Event:declare('day',tq.Day)
    Event:declare('amount',tq.Number)
    Calendar.total=Event.amount:sum{by=Event.day}:at(Calendar.day)
    Event.code=Event.key.code
    expect.equal(tq.type_of(Calendar.day),tq.Day)
    expect.equal(tq.type_of(Calendar.total),tq.Number|nil)
    expect.equal(tq.type_of(Event.key.source),tq.String)
    expect.equal(tq.type_of(Event.code),tq.String)
  end)

  it('infers declared formulas while keeping declared source types',function()
    local ns=tq.file_namespace('formula_types')
    ns.Row=tq.dimension(tq.Number)
    local Row=ns.Row.with_namespace(ns)
    Row:declare('amount',tq.Number|nil)
    Row:declare('flag',tq.Bool)
    Row.doubled=Row.amount*2
    Row.present=Row.amount:is_not():choose(Row.amount,0)
    expect.equal(tq.type_of(Row.amount),tq.Number|nil)
    expect.equal(tq.type_of(Row.doubled),tq.Number|nil)
    expect.equal(tq.type_of(Row.present),tq.Number)
    expect.equal(tq.type_of(Row.flag),tq.Bool)
  end)

  it('narrows guarded values without changing the source contract',function()
    local ns=tq.file_namespace('numeric_guard')
    ns.Row=tq.dimension(tq.Number)
    local Row=ns.Row.with_namespace(ns)
    Row:declare('value',tq.Number|nil)
    Row:declare('other',tq.Number)
    Row:declare('flag',tq.Bool|nil)
    local positive=Row.value:gt(0)
    local nonnull=Row.value:is_not()
    expect.equal(tq.type_of(positive:choose(Row.value*2,0)),tq.Number)
    expect.equal(tq.type_of(positive:choose(0,Row.value)),tq.Number|nil)
    expect.equal(tq.type_of(Row.flag:choose(Row.other,Row.value)),tq.Number|nil)
    expect.equal(tq.type_of(nonnull:choose(Row.value,0)),tq.Number)
    expect.equal(tq.type_of(Row.value),tq.Number|nil)
  end)

  it('removes an unreachable case default only for exhaustive domains',function()
    local ns=tq.file_namespace('closed_case')
    ns.Row=tq.dimension(tq.Number)
    local Row=ns.Row.with_namespace(ns)
    Row:declare('side',tq.type_of('buy')|tq.type_of('sell'))
    local mapped=Row.side:case{{'buy','site'},{'sell','user'},default=nil}
    local check=require('typeql.dimensions.core').check_literal
    expect.falsy(check(tq.type_of(mapped),nil))
    expect.truthy(check(tq.type_of(mapped),'site'))
    expect.truthy(check(tq.type_of(mapped),'user'))
    expect.truthy(check(tq.type_of(Row.side:case{{'buy','site'},default=nil}),nil))
    expect.truthy(check(tq.type_of(Row.side:case{{'buy',nil},{'sell','user'},default=nil}),nil))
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
end)
