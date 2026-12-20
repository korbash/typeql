
local fixture = tq.use('sql_fixtures')
local query = fixture.queries('imports')
local input = tq.file_namespace('input')
local tables = 'sql.imports.tables'
input.ARow = tq.dimension{key = tq.Number}
input.B = tq.dimension{key = tq.String}
input.Person = tq.dimension{key = tq.String}

-- The storage of A keeps copies of one fact: its rows are a base of their
-- own keyed by the load number, and A collapses the copies by its id.
local ARow = input.ARow:with_namespace(input)
ARow.load_id = ARow.id.key[1]
ARow:declare('identifier', tq.Number)
ARow:declare('amount', tq.Number)
ARow:declare('backend', tq.String)
ARow:require_storage{from = {fixture.table(input.ARow, ARow, tables, 'ImportA', {table='ImportAStorage'},
  {{'load_id', ARow.id.key[1]}, {'id', 'identifier'}, {'amount'}, {'backend'}})}}
local decoded = tq.file_namespace('grouped_a')
tq.set_default_namespace(decoded)
local key = ARow.identifier
local grouped = key:image{'identifier'}
-- Copies have identical values for each declared key.
grouped.amount = ARow.amount:min{by=key}
grouped.backend = ARow.backend:min{by=key}
input:with_fields_in(decoded).A = grouped
local A = input.A:with_namespace(decoded)

local B = input.B:with_namespace(input)
B.identifier = B.id.key[1]
B:declare('amount', tq.Number)
B:declare('extra', tq.Bool)
B:require_storage{from = {fixture.table(input.B, B, tables, 'ImportB', {table='ImportBStorage'},
  {{'id'}, {'amount'}, {'extra'}})}}

local both = tq.one_of{input.A,input.B}
both.identifier = both:case{{both:is(input.A),A.identifier},{both:is(input.B),B.id.key[1]}}
input:with_fields_in(tq.namespace('sql.imports.logical_identifiers')).Both=both
both=input.Both
local id = both:case{{both:is(input.A),A.identifier:to_string()},{both:is(input.B),B.id.key[1]}}
local amount = both:case{{both:is(input.A),A.amount},{both:is(input.B),B.amount}}
local public = query('public', both, {identifier=id,amount=amount,extra=B.extra})
query('diagnostic', both, {identifier=id,backend=A.backend})
query('empty_count', tq.Unit, {value=both:count()})
query('hidden_identity', both, {label='same'})

local filtered = both:filter(public.amount:gt(1))
local computed = tq.file_namespace('computed')
filtered.twice = public.amount * 2
input:with_fields_in(computed).Filtered=filtered
local renamed = input.Filtered:with_namespace(computed:rename{twice='double_amount'})
query('filtered', input.Filtered, {amount=public.amount,double_amount=renamed.double_amount})

local Person = input.Person:with_namespace(input)
Person.identifier = Person.id.key[1]
Person:require_storage{from = {fixture.table(input.Person, Person, tables, 'ImportPeople', {}, {{'id'}})}}
local aliases = Person:with_namespace(tq.file_namespace('aliases'))
aliases.user = Person.id.key[1]:inverse(Person.id.key[1])
aliases.user_id = aliases.user
local selected = Person:filter(Person.id.key[1]:eq('u1'))
query('membership', Person, {identifier=Person.id.key[1],selected=aliases.user:is(selected)})
local matching = Person:filter(aliases.user_id:is(selected))
query('identity_aliases', matching, {identifier=Person.id.key[1]})
