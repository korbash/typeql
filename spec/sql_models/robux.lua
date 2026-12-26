-- RobuxPurchase shape (docs/reverse-sources.md «Части и посторонние строки»):
-- four parts over three raw tables. Two parts store filters of one withdrawal
-- table with disjoint sets of method literals; the table also holds rows of
-- other methods (also a null method), so each part states its row condition
-- with a table inverse. The identity is a tuple of a source literal, given by
-- the part filter, and a stored native id; it is the inferred row key of the
-- superpass and gift card parts. SQL size and VARIANT joins are measured by
-- the sql_suite group `robux`.

local schema = tq.namespace('sql.robux.schema')
local function literal(value) return tq.value(tq.String, value) end
local Source = literal('gamepass') | literal('fastpass') | literal('superpass') | literal('giftcard')
local Identity = tq.product{source=Source, native_id=tq.String}
schema.Purchase = tq.dimension{key = Identity}
local Purchase = schema.Purchase
local purchase = Purchase:with_namespace(schema)
purchase.identifier = purchase.id.key
purchase:declare('user', tq.String | nil)
purchase:declare('time', tq.Time)
purchase:declare('total', tq.Number)
purchase:declare('status', tq.String | nil)
-- Only withdrawal parts store a payment method; it is not recovered.
purchase:declare('method_id', tq.Integer | nil)
purchase.source = purchase.id.key.source
tq.use(schema)

local dwh = tq.namespace('sql.robux.dwh')
local function part(source, table, key)
  return Purchase:filter(Purchase.id.key.source:eq(source))
    :materialized_as{database='fixture', table=table, key=key}
end
local function withdrawals(source, methods)
  -- The explicit key is a tuple whose method may be null: the table keys all
  -- its rows, including the foreign ones.
  local w = part(source, 'back_withdrawals', {'WITHDRAWAL_ID', 'METHOD_ID'})
  w.WITHDRAWAL_ID = w.id.key.native_id
  w.METHOD_ID = w.method_id
  w.W_USER = w.user
  w.W_AMOUNT = w.total
  w.W_STATUS = w.status
  w.W_CREATED = w.time
  w.W_NOTE = tq.unused
  w.W_WALLET = tq.unused
  w:with_inverse(function(rows) return rows:filter(rows.METHOD_ID:is(table.unpack(methods))) end)
  return w
end
dwh.GAMEPASSES = withdrawals('gamepass', {1, 2})
dwh.FASTPASSES = withdrawals('fastpass', {5})
local s = part('superpass', 'superpasses')
s.PASS_ID = s.id.key.native_id
s.PASS_USER = s.user
s.PASS_PRICE = s.total
s.PASS_STATUS = s.status
s.PASS_CREATED = s.time
s.MONTHS = tq.unused
dwh.SUPERPASSES = s
local g = part('giftcard', 'gift_cards')
g.GIFT_ID = g.id.key.native_id
g.GIFT_USER = g.user
g.GIFT_PRICE = g.total
g.GIFT_STATUS = g.status
g.GIFT_CREATED = g.time
g.CODE = tq.unused
dwh.GIFTCARDS = g
Purchase:with_namespace(schema:only{'identifier', 'user', 'time', 'total', 'status'})
  :require_storage{from = {dwh.GAMEPASSES, dwh.FASTPASSES, dwh.SUPERPASSES, dwh.GIFTCARDS}}

local output = Purchase:with_namespace(tq.namespace('sql.robux.output'))
output.identity_source = purchase.id.key.source
output.identity_id = purchase.id.key.native_id
for _, name in ipairs{'user', 'time', 'total', 'status'} do output[name] = purchase[name] end
local queries = tq.namespace('sql.robux.queries')
local since = tq.value(tq.Time, '2026-01-02T00:00:00Z')
queries.recent = Purchase:filter(purchase.time:gte(since))
queries.gamepass = Purchase:filter(purchase.source:eq('gamepass'))
-- Every conjunct of a filter chain reaches the reads of every part.
queries.range = Purchase:filter(purchase.time:gte(since))
  :filter(purchase.time:lt(tq.value(tq.Time, '2026-01-05T00:00:00Z')))
-- A filter over a window of all purchases stays above the window.
queries.top3 = Purchase:filter(purchase.total:row_number{order_by=purchase.total}:lte(3))
queries.count = tq.Unit
local count = tq.Unit:with_namespace(tq.namespace('sql.robux.count'))
count.value = Purchase:count()

-- A window ranks all purchases: a preview filter stays above it.
local ranked = Purchase:with_namespace(tq.namespace('sql.robux.ranked'))
ranked.identity_source = purchase.id.key.source
ranked.identity_id = purchase.id.key.native_id
ranked.rank = purchase.total:row_number{order_by=purchase.total}
-- A fact with a null partition key gets null; null order keys sort last.
ranked.user_rank = purchase.total:row_number{partition_by=purchase.user, order_by=purchase.total}
ranked.status_rank = purchase.total:row_number{order_by={purchase.status, purchase.total}}
-- A zero divisor gives null instead of failing the query.
ranked.share = purchase.total / (purchase.total - 10)
