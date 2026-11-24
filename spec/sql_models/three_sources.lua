-- Three raw tables store the parts of one dimension, split by the literal of
-- the identity source (docs/reverse-sources.md «Части и посторонние строки»).
-- Every part stores the native id of the identity: with the source literal of
-- the part filter it gives the row key, except for the withdrawals, whose key
-- is explicit. The query filters the recovered facts by a date, like a
-- preview over recent purchases. SQL size and VARIANT joins of this shape are
-- measured by the sql_suite group `three_sources`.
local tq = require('typeql')
local schema = tq.namespace('sql.three_sources.schema')
local function literal(value) return tq.value(tq.String, value) end
local Identity = tq.product{
  source=literal('gift') | literal('pass') | literal('withdrawal'), native_id=tq.String,
}
schema.Purchase = tq.dimension()
local Purchase = schema.Purchase
local purchase = Purchase:with_namespace(schema)
purchase:declare('id', Identity, {inverse=true})
purchase:declare('user', tq.String | nil)
purchase:declare('time', tq.Time)
purchase:declare('amount', tq.Number)
purchase:declare('status', tq.String | nil)
purchase.source = purchase.id.source
purchase.native_id = purchase.id.native_id
tq.use(schema)

local dwh = tq.namespace('sql.three_sources.dwh')
local function part(source, table, key)
  return Purchase:filter(Purchase.id.source:eq(source))
    :materialized_as{database='fixture', table=table, key=key}
end
local g = part('gift', 'gift_cards')
g.GIFT_ID = g.id.native_id
g.GIFT_USER = g.user
g.GIFT_PRICE = g.amount
g.GIFT_STATUS = g.status
g.GIFT_CREATED = g.time
g.ROBUX = tq.unused
g.CODE = tq.unused
g.GIFT_UPDATED = tq.unused
dwh.GIFTS = g
local p = part('pass', 'superpasses')
p.PASS_ID = p.id.native_id
p.PASS_USER = p.user
p.PASS_PRICE = p.amount
p.PASS_STATUS = p.status
p.PASS_CREATED = p.time
p.MONTHS = tq.unused
p.RENEWED = tq.unused
p.PASS_NOTE = tq.unused
dwh.PASSES = p
local w = part('withdrawal', 'withdrawals', {'REFERENCE'})
w.REFERENCE = w.id.native_id
w.WALLET_USER = w.user
w.WITHDRAWN = w.amount
w.WITHDRAWAL_STATUS = w.status
w.WITHDRAWN_AT = w.time
w.CURRENCY = tq.unused
w.WALLET = tq.unused
w.WITHDRAWAL_NOTE = tq.unused
dwh.WITHDRAWALS = w
Purchase:from{dwh.GIFTS, dwh.PASSES, dwh.WITHDRAWALS}

local output = Purchase:with_namespace(tq.namespace('sql.three_sources.output'))
output.identity_source = purchase.id.source
output.identity_id = purchase.id.native_id
for _, name in ipairs{'source', 'native_id', 'user', 'time', 'amount', 'status'} do
  output[name] = purchase[name]
end
local queries = tq.namespace('sql.three_sources.queries')
local since = tq.value(tq.Time, '2026-01-02T00:00:00Z')
queries.recent = Purchase:filter(purchase.time:gte(since))
queries.count = tq.Unit
local count = tq.Unit:with_namespace(tq.namespace('sql.three_sources.count'))
count.value = queries.recent:count()
