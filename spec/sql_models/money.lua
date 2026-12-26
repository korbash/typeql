
local fixture = tq.use('sql_fixtures')
local query = fixture.queries('money')
local input = tq.file_namespace('input')
input.A = tq.dimension{key = tq.Number}
input.B = tq.dimension{key = tq.String}
input.Currency = tq.dimension{key = tq.String}
local A = input.A:with_namespace(input)
local B = input.B:with_namespace(input)
local Currency = input.Currency
local currency = Currency:with_namespace(input)
currency.identifier = currency.id.key[1]
local tables = 'sql.money.tables'
local currencies = fixture.rows(Currency, currency, tables, 'Currencies', {{id='rub'},{id='usd'}}, {{'id'}})
currency:require_storage{from = {currencies}}
local Price = tq.product{amount=tq.Number | nil,currency=Currency | nil}
local Nested = tq.product{price=Price,enabled=tq.Bool}
-- A non-null reference inside a recovered tuple stays non-null: a dangling
-- currency id would violate the trusted contract of the stored composition.
local RequiredPrice = tq.product{amount=tq.Number,currency=Currency}
A.identifier = A.id.key[1]
A:declare('price', Price)
A:declare('nested', Nested)
B.identifier = B.id.key[1]
B:declare('price', RequiredPrice)
B:declare('only_b', tq.Bool)

-- A reference is stored as the id of its currency (rule 4); tuples are
-- assembled from their stored components (rule 2).
local function currency_id(value) return value:with_namespace(input).id.key[1] end
A:require_storage{from = {fixture.table(input.A, A, tables, 'MoneyA', {}, {
  {'id'}, {'amount', A.price.amount}, {'currency', currency_id(A.price.currency)},
  {'nested_amount', A.nested.price.amount}, {'nested_currency', currency_id(A.nested.price.currency)},
  {'flag', A.nested.enabled},
})}}
B:require_storage{from = {fixture.table(input.B, B, tables, 'MoneyB', {}, {
  {'id'}, {'amount', B.price.amount}, {'currency', currency_id(B.price.currency)}, {'only_b'},
})}}

query('scalar', A, {amount=A.price.amount,currency=currency_id(A.price.currency)})
query('nested', A, {amount=A.nested.price.amount,currency=currency_id(A.nested.price.currency),flag=A.nested.enabled})
local computed = A:with_namespace(tq.file_namespace('computed'))
computed.price = tq.tuple{amount=A.price.amount*2,currency=A.price.currency}
query('doubled', A, {amount=computed.price.amount,currency=currency_id(computed.price.currency)})
local all = tq.one_of{input.A,input.B}
local fields = tq.file_namespace('union_output')
all.price = all:case{{all:is(input.A),A.price},{all:is(input.B),B.price}}
input:with_fields_in(fields).All = all
all = input.All
local output = all:with_namespace(fields)
query('money_union', all, {amount=output.price.amount,currency=currency_id(output.price.currency),only_b=B.only_b})
local logical = all:with_namespace(tq.namespace('sql.money.logical_identifiers'))
logical.identifier = all:case{{all:is(input.A),A.id.key[1]},{all:is(input.B),B.id.key[1]}}
query('identifiers', all, {identifier=all:case{{all:is(input.A),A.id.key[1]:to_string()},{all:is(input.B),B.id.key[1]}}})
query('hidden_identity', all, {label='same'})
