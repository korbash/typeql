-- Exact results and SQL shapes of recovered tables (semantics §3.4,
-- §5.4.1 rules 4, 5 and 7): string literals keep their bytes, a window
-- partitioned by a reference gives null for a null or dangling reference,
-- an Integer stored as `qty * 2` is recovered as an Integer (an odd stored
-- value is outside the image), every conjunct of a filter chain reaches the
-- table reads, a part whose literal contradicts the filter is not read, and
-- a table is read once however many lookups and aggregates use it. The
-- sql_suite group `shapes` holds the seeds and the exact counts.

local schema = tq.namespace('sql.shapes.schema')
schema.User = tq.dimension{key = tq.Integer}
schema.Bot = tq.dimension{key = tq.Integer}
schema.Deal = tq.dimension{key = tq.Integer}
schema.Order = tq.dimension{key = tq.Integer}
schema.Purchase = tq.dimension{key = tq.Integer}
schema.Kind = tq.dimension{key = tq.String}
local User, Bot, Deal, Order = schema.User, schema.Bot, schema.Deal, schema.Order
local Purchase, Kind = schema.Purchase, schema.Kind
local user = User:with_namespace(schema)
user.identifier = user.id.key[1]
user:declare('country', tq.String | nil)
local bot = Bot:with_namespace(schema)
bot.identifier = bot.id.key[1]
-- A filtered subset of User: a reference into it checks the filter.
schema.Vip = User:filter(user.country:eq('DE'))
local deal = Deal:with_namespace(schema)
deal.identifier = deal.id.key[1]
deal:declare('amount', tq.Number)
deal:declare('buyer', User | nil)
deal:declare('qty', tq.Integer)
deal:declare('note', tq.String | nil)
deal:declare('vip', schema.Vip | nil)
local order = Order:with_namespace(schema)
order.identifier = order.id.key[1]
order:declare('buyer', User | Bot | nil)
local purchase = Purchase:with_namespace(schema)
purchase.identifier = purchase.id.key[1]
purchase:declare('kind', tq.value(tq.String, 'card') | tq.value(tq.String, 'cash'))
purchase:declare('amount', tq.Number)
local kind = Kind:with_namespace(schema)
kind.identifier = kind.id.key[1]
kind:declare('title', tq.String | nil)
schema.Buyer = tq.one_of{User, Bot}
local Buyer = schema.Buyer
Buyer:with_namespace(schema).key = Buyer:case{{Buyer:is(User), User.id.key[1]}, {Buyer:is(Bot), Bot.id.key[1]}}
tq.use(schema)

local dwh = tq.namespace('sql.shapes.dwh')
local u = User:materialized_as{database='fixture', table='shape_users'}
u.USER_ID = u.id.key[1]
u.COUNTRY = u.country
dwh.USERS = u
local b = Bot:materialized_as{database='fixture', table='shape_bots'}
b.BOT_ID = b.id.key[1]
dwh.BOTS = b
local t = Deal:materialized_as{database='fixture', table='shape_deals'}
t.DEAL_ID = t.id.key[1]
t.AMOUNT = t.amount
t.BUYER_ID = t.buyer.id.key[1]
-- Rule 5 on an Integer: the inverse keeps the type; an odd value is null.
t.QTY2 = t.qty * 2
t.NOTE = t.note
t.VIP_ID = t.vip.id.key[1]
dwh.DEALS = t
local o = Order:materialized_as{database='fixture', table='shape_orders'}
o.ORDER_ID = o.id.key[1]
o.BUYER_KIND = Order:case{{Order.buyer:is(User), 'user'}, {Order.buyer:is(Bot), 'bot'}}
o.BUYER_ID = Order.buyer:with_namespace(schema).key
dwh.ORDERS = o
local function part(literal, table)
  local p = Purchase:filter(Purchase.kind:eq(literal))
    :materialized_as{database='fixture', table=table}
  p.ID = p.id.key[1]
  p.AMOUNT = p.amount
  return p
end
dwh.CARD = part('card', 'shape_card')
dwh.CASH = part('cash', 'shape_cash')
local c = tq.catalog{schema=Kind, rows={
  {ID="line1\nline2", TITLE="tab\there"},
  {ID="b", TITLE="cr\r\nlf"},
}}
c.ID = c.id.key[1]
c.TITLE = c.title
dwh.KINDS = c
User:require_storage{from = {dwh.USERS}}
Bot:require_storage{from = {dwh.BOTS}}
Deal:require_storage{from = {dwh.DEALS}}
Order:require_storage{from = {dwh.ORDERS}}
Purchase:require_storage{from = {dwh.CARD, dwh.CASH}}
Kind:require_storage{from = {dwh.KINDS}}

local queries = tq.namespace('sql.shapes.queries')
local deals = Deal:with_namespace(tq.namespace('sql.shapes.deals'))
deals.identifier = deal.id.key[1]
deals.qty = deal.qty
deals.rn = deal.amount:row_number{partition_by=deal.buyer, order_by=deal.amount}
deals.prev = deal.amount:lag{partition_by=deal.buyer, order_by=deal.amount}
deals.vip = deal.vip.id.key[1]
queries.deals = Deal
queries.notes = Deal:filter(deal.note:ne("a\nb\tc\r\nd"))
local ids = Deal:with_namespace(tq.namespace('sql.shapes.ids'))
ids.identifier = deal.id.key[1]
ids.note = deal.note

-- Two aggregates by one key read each table once.
local users = User:with_namespace(tq.namespace('sql.shapes.users'))
users.identifier = user.id.key[1]
users.n = Deal:count{by=deal.buyer}
users.total = deal.amount:sum{by=deal.buyer}
queries.users = User

local orders = Order:with_namespace(tq.namespace('sql.shapes.orders'))
orders.identifier = order.id.key[1]
orders.is_bot = order.buyer:is(Bot)
orders.is_user = order.buyer:is(User)
orders.nobuyer = order.buyer:is()
queries.orders = Order

local purchases = Purchase:with_namespace(tq.namespace('sql.shapes.purchases'))
purchases.identifier = purchase.id.key[1]
purchases.amount = purchase.amount
queries.cash_big = Purchase:filter(purchase.kind:eq('cash')):filter(purchase.amount:gt(15))
queries.range = Purchase:filter(purchase.amount:gte(10)):filter(purchase.amount:lt(30))

local kinds = Kind:with_namespace(tq.namespace('sql.shapes.kinds'))
kinds.identifier = kind.id.key[1]
kinds.title = kind.title
queries.kinds = Kind:filter(kind.id.key[1]:eq("line1\nline2"))
