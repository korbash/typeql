local tq = require('typeql')
local fixture = require('support')
local query = fixture.queries('constants')
local schema = tq.file_namespace('schema')
schema.Values = tq.dimension(tq.Integer)
local Values = schema.Values.with_namespace(schema)
Values:declare('id', tq.Integer, {inverse=true})
Values:declare('amount', tq.Number | nil)
local storage = Values:materialized_as{database='fixture',table='ValueRows'}
fixture.bind(Values, {source=storage,namespace='sql.constants.values'}, function(out,raw)
  out.id = raw.id
  out.amount = raw.amount
end)

local function display(name, constant)
  local price = tq.tuple{amount=Values.amount,currency=constant('usd')}
  local fixed = tq.tuple{amount=constant(0),currency=constant('usd')}
  query(name, Values, {
    id=Values.id, amount=Values.amount, zero=constant(0), flag=constant(false), note=constant(''),
    price_amount=price.amount, currency=price.currency,
    fixed_amount=fixed.amount, fixed_currency=fixed.currency,
  })
end
display('plain', function(value) return value end)
display('anchored', function(value) return Values.amount:literal(value) end)
query('cases', Values, {
  id=Values.id,
  flag=Values:case{{Values.amount:gt(0),false},default=true},
  skipped=Values:case{{false,999},default=Values.amount},
  nullable=Values:case{{Values.amount:gt(0)},default=0},
})
query('explicit', Values, {zero=0,flag=false})
query('assigned', Values, {id=Values.id,zero=0,flag=false,note=''})
