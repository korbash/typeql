
local fixture = tq.use('sql_fixtures')
local query = fixture.queries('imports')
local input = tq.file_namespace('input')
local tables = 'sql.imports.tables'
input.ARow = tq.dimension()
input.B = tq.dimension()
input.Person = tq.dimension()

-- The storage of A keeps copies of one fact: its rows are a base of their
-- own keyed by the load number, and A collapses the copies by its id.
local ARow = input.ARow:with_namespace(input)
ARow:declare('load_id', tq.Number, {inverse=true})
ARow:declare('id', tq.Number)
ARow:declare('amount', tq.Number)
ARow:declare('backend', tq.String)
ARow:require_storage{from = {fixture.table(input.ARow, ARow, tables, 'ImportA', {table='ImportAStorage'},
  {{'load_id'}, {'id'}, {'amount'}, {'backend'}})}}
local decoded = tq.file_namespace('grouped_a')
tq.set_default_namespace(decoded)
local key = ARow.id
local grouped = key:image{'id'}
-- Copies have identical values for each declared key.
grouped.amount = ARow.amount:min{by=key}
grouped.backend = ARow.backend:min{by=key}
input:with_fields_in(decoded).A = grouped
local A = input.A:with_namespace(decoded)

local B = input.B:with_namespace(input)
B:declare('id', tq.String, {inverse=true})
B:declare('amount', tq.Number)
B:declare('extra', tq.Bool)
B:require_storage{from = {fixture.table(input.B, B, tables, 'ImportB', {table='ImportBStorage'},
  {{'id'}, {'amount'}, {'extra'}})}}

local both = tq.one_of{input.A,input.B}
both.id = both:case{{both:is(input.A),A.id},{both:is(input.B),B.id}}
input:with_fields_in(tq.namespace('sql.imports.logical_identifiers')).Both=both
both=input.Both
local id = both:case{{both:is(input.A),A.id:to_string()},{both:is(input.B),B.id}}
local amount = both:case{{both:is(input.A),A.amount},{both:is(input.B),B.amount}}
local public = query('public', both, {id=id,amount=amount,extra=B.extra})
query('diagnostic', both, {id=id,backend=A.backend})
query('empty_count', tq.Unit, {value=both:count()})
query('hidden_identity', both, {label='same'})

local filtered = both:filter(public.amount:gt(1))
local computed = tq.file_namespace('computed')
filtered.twice = public.amount * 2
input:with_fields_in(computed).Filtered=filtered
local renamed = input.Filtered:with_namespace(computed:rename{twice='double_amount'})
query('filtered', input.Filtered, {amount=public.amount,double_amount=renamed.double_amount})

local Person = input.Person:with_namespace(input)
Person:declare('id', tq.String, {inverse=true})
Person:require_storage{from = {fixture.table(input.Person, Person, tables, 'ImportPeople', {}, {{'id'}})}}
local aliases = Person:with_namespace(tq.file_namespace('aliases'))
aliases.user = Person.id:inverse(Person.id)
aliases.user_id = aliases.user
local selected = Person:filter(Person.id:eq('u1'))
query('membership', Person, {id=Person.id,selected=aliases.user:is(selected)})
local matching = Person:filter(aliases.user_id:is(selected))
query('identity_aliases', matching, {id=Person.id})
