
local fixture = tq.use('sql_fixtures')
local query = fixture.queries('constants')
local schema = tq.file_namespace('schema')
schema.Values = tq.dimension{key = tq.Integer}
local Values = schema.Values:with_namespace(schema)
Values.identifier = Values.id.key[1]
Values:declare('amount', tq.Number | nil)
Values:require_storage{from = {fixture.table(schema.Values, Values, 'sql.constants.tables', 'Values',
  {table='ValueRows'}, {{'id'}, {'amount'}})}}

local function display(name, constant)
  local price = tq.tuple{amount=Values.amount,currency=constant('usd')}
  local fixed = tq.tuple{amount=constant(0),currency=constant('usd')}
  query(name, Values, {
    identifier=Values.id.key[1], amount=Values.amount, zero=constant(0), flag=constant(false), note=constant(''),
    price_amount=price.amount, currency=price.currency,
    fixed_amount=fixed.amount, fixed_currency=fixed.currency,
  })
end
display('plain', function(value) return value end)
display('anchored', function(value) return Values.amount:literal(value) end)
query('cases', Values, {
  identifier=Values.id.key[1],
  flag=Values:case{{Values.amount:gt(0),false},default=true},
  skipped=Values:case{{false,999},default=Values.amount},
  nullable=Values:case{{Values.amount:gt(0)},default=0},
})
query('explicit', Values, {zero=0,flag=false})
query('assigned', Values, {identifier=Values.id.key[1],zero=0,flag=false,note=''})
