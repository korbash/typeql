local tq = require('typeql')
local fixture = require('support')
local query = fixture.queries('imports')
local input = tq.file_namespace('input')
input.A = tq.dimension()
input.B = tq.dimension()
input.Person = tq.dimension()

local A = input.A:with_namespace(input)
A:declare('id', tq.Number, {inverse=true})
A:declare('amount', tq.Number)
A:declare('backend', tq.String)
local a = A:materialized_as{database='fixture',table='ImportAStorage'}
local decoded = tq.file_namespace('grouped_a')
tq.set_default_namespace(decoded)
A:from(a, function(read)
  local raw = read:with_namespace(a.columns)
  local key = raw.id
  local grouped = key:image{'id'}
  -- Copies have identical values for each declared key.
  grouped.amount = raw.amount:min{by=key}
  grouped.backend = raw.backend:min{by=key}
  decoded:with_fields_in(decoded).Rows = grouped
  return decoded.Rows:with_namespace(decoded)
end, {identity='id'})

local B = input.B:with_namespace(input)
B:declare('id', tq.String, {inverse=true})
B:declare('amount', tq.Number)
B:declare('extra', tq.Bool)
local b = B:materialized_as{database='fixture',table='ImportBStorage'}
fixture.bind(B, {namespace='sql.imports.b',source=b}, function(out,raw)
  out.id = raw.id
  out.amount = raw.amount
  out.extra = raw.extra
end)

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
local people = Person:materialized_as{database='fixture',table='ImportPeople'}
fixture.bind(Person, {namespace='sql.imports.people',source=people}, function(out,raw) out.id = raw.id end)
local aliases = Person:with_namespace(tq.file_namespace('aliases'))
aliases.user = Person.id:inverse(Person.id)
aliases.user_id = aliases.user
local selected = Person:filter(Person.id:eq('u1'))
query('membership', Person, {id=Person.id,selected=aliases.user:is(selected)})
local matching = Person:filter(aliases.user_id:is(selected))
query('identity_aliases', matching, {id=Person.id})
