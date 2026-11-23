local tq = require('typeql')
local fixture = require('support')
local query = fixture.queries('money')
local input = tq.file_namespace('input')
input.A = tq.dimension()
input.B = tq.dimension()
input.Currency = tq.dimension()
local A = input.A:with_namespace(input)
local B = input.B:with_namespace(input)
local Currency = input.Currency
local currency = Currency:with_namespace(input)
currency:declare('id', tq.String, {inverse=true})
local currencies = tq.catalog{schema=currency,rows={{id='rub'},{id='usd'}}}
fixture.bind(currency, {namespace='sql.money.currency',source=currencies}, function(out,raw) out.id=raw.id end)
local Price = tq.product{amount=tq.Number | nil,currency=Currency | nil}
local Nested = tq.product{price=Price,enabled=tq.Bool}
local RequiredPrice = tq.product{amount=tq.Number,currency=Currency}
A:declare('id', tq.Number, {inverse=true})
A:declare('price', Price)
A:declare('nested', Nested)
B:declare('id', tq.String, {inverse=true})
B:declare('price', RequiredPrice)
B:declare('only_b', tq.Bool)

local a = fixture.storage(A, 'sql.money.a', 'MoneyA', {
  id=A.id,amount=A.price.amount,currency=A.price.currency,nested_amount=A.nested.price.amount,
  nested_currency=A.nested.price.currency,flag=A.nested.enabled,
})
fixture.bind(A, a, function(out,raw)
  out.id = raw.id
  out.price = tq.tuple{amount=raw.amount,currency=raw.currency}
  out.nested = tq.tuple{price=tq.tuple{amount=raw.nested_amount,currency=raw.nested_currency},enabled=raw.flag}
end)
local b = fixture.storage(B, 'sql.money.b', 'MoneyB', {
  id=B.id,amount=B.price.amount,currency=B.price.currency,only_b=B.only_b,
})
fixture.bind(B, b, function(out,raw)
  out.id = raw.id
  out.price = tq.tuple{amount=raw.amount,currency=raw.currency}
  out.only_b = raw.only_b
end)

query('scalar', A, {amount=A.price.amount,currency=A.price.currency})
query('nested', A, {amount=A.nested.price.amount,currency=A.nested.price.currency,flag=A.nested.enabled})
local computed = A:with_namespace(tq.file_namespace('computed'))
computed.price = tq.tuple{amount=A.price.amount*2,currency=A.price.currency}
query('doubled', A, {amount=computed.price.amount,currency=computed.price.currency})
local all = tq.one_of{input.A,input.B}
local fields = tq.file_namespace('union_output')
all.price = all:case{{all:is(input.A),A.price},{all:is(input.B),B.price}}
input:with_fields_in(fields).All = all
all = input.All
local output = all:with_namespace(fields)
query('money_union', all, {amount=output.price.amount,currency=output.price.currency,only_b=B.only_b})
local logical = all:with_namespace(tq.namespace('sql.money.logical_identifiers'))
logical.id = all:case{{all:is(input.A),A.id},{all:is(input.B),B.id}}
query('identifiers', all, {id=all:case{{all:is(input.A),A.id:to_string()},{all:is(input.B),B.id}}})
query('hidden_identity', all, {label='same'})
