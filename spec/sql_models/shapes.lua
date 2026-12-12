-- Exact results and SQL shapes of recovered tables (semantics §3.4,
-- §5.4.1 rules 4, 5 and 7): string literals keep their bytes, a window
-- partitioned by a reference gives null for a null or dangling reference,
-- an Integer stored as `qty * 2` is recovered as an Integer (an odd stored
-- value is outside the image), every conjunct of a filter chain reaches the
-- table reads, a part whose literal contradicts the filter is not read, and
-- a table is read once however many lookups and aggregates use it. The
-- sql_suite group `shapes` holds the seeds and the exact counts.

local schema = tq.namespace('sql.shapes.schema')
schema.User = tq.dimension()
schema.Bot = tq.dimension()
schema.Deal = tq.dimension()
schema.Order = tq.dimension()
schema.Purchase = tq.dimension()
schema.Kind = tq.dimension()
local User, Bot, Deal, Order = schema.User, schema.Bot, schema.Deal, schema.Order
local Purchase, Kind = schema.Purchase, schema.Kind
local user = User:with_namespace(schema)
user:declare('id', tq.Integer, {inverse=true})
user:declare('country', tq.String | nil)
local bot = Bot:with_namespace(schema)
bot:declare('id', tq.Integer, {inverse=true})
-- A filtered subset of User: a reference into it checks the filter.
schema.Vip = User:filter(user.country:eq('DE'))
local deal = Deal:with_namespace(schema)
deal:declare('id', tq.Integer, {inverse=true})
deal:declare('amount', tq.Number)
deal:declare('buyer', User | nil)
deal:declare('qty', tq.Integer)
deal:declare('note', tq.String | nil)
deal:declare('vip', schema.Vip | nil)
local order = Order:with_namespace(schema)
order:declare('id', tq.Integer, {inverse=true})
order:declare('buyer', User | Bot | nil)
local purchase = Purchase:with_namespace(schema)
purchase:declare('id', tq.Integer, {inverse=true})
purchase:declare('kind', tq.value(tq.String, 'card') | tq.value(tq.String, 'cash'))
purchase:declare('amount', tq.Number)
local kind = Kind:with_namespace(schema)
kind:declare('id', tq.String, {inverse=true})
kind:declare('title', tq.String | nil)
schema.Buyer = tq.one_of{User, Bot}
local Buyer = schema.Buyer
Buyer:with_namespace(schema).key = Buyer:case{{Buyer:is(User), User.id}, {Buyer:is(Bot), Bot.id}}
tq.use(schema)

local dwh = tq.namespace('sql.shapes.dwh')
local u = User:materialized_as{database='fixture', table='shape_users'}
u.USER_ID = u.id
u.COUNTRY = u.country
dwh.USERS = u
local b = Bot:materialized_as{database='fixture', table='shape_bots'}
b.BOT_ID = b.id
dwh.BOTS = b
local t = Deal:materialized_as{database='fixture', table='shape_deals'}
t.DEAL_ID = t.id
t.AMOUNT = t.amount
t.BUYER_ID = t.buyer.id
-- Rule 5 on an Integer: the inverse keeps the type; an odd value is null.
t.QTY2 = t.qty * 2
t.NOTE = t.note
t.VIP_ID = t.vip.id
dwh.DEALS = t
local o = Order:materialized_as{database='fixture', table='shape_orders'}
o.ORDER_ID = o.id
o.BUYER_KIND = Order:case{{Order.buyer:is(User), 'user'}, {Order.buyer:is(Bot), 'bot'}}
o.BUYER_ID = Order.buyer:with_namespace(schema).key
dwh.ORDERS = o
local function part(literal, table)
  local p = Purchase:filter(Purchase.kind:eq(literal))
    :materialized_as{database='fixture', table=table}
  p.ID = p.id
  p.AMOUNT = p.amount
  return p
end
dwh.CARD = part('card', 'shape_card')
dwh.CASH = part('cash', 'shape_cash')
local c = tq.catalog{schema=Kind, rows={
  {ID="line1\nline2", TITLE="tab\there"},
  {ID="b", TITLE="cr\r\nlf"},
}}
c.ID = c.id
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
deals.id = deal.id
deals.qty = deal.qty
deals.rn = deal.amount:row_number{partition_by=deal.buyer, order_by=deal.amount}
deals.prev = deal.amount:lag{partition_by=deal.buyer, order_by=deal.amount}
deals.vip = deal.vip.id
queries.deals = Deal
queries.notes = Deal:filter(deal.note:ne("a\nb\tc\r\nd"))
local ids = Deal:with_namespace(tq.namespace('sql.shapes.ids'))
ids.id = deal.id
ids.note = deal.note

-- Two aggregates by one key read each table once.
local users = User:with_namespace(tq.namespace('sql.shapes.users'))
users.id = user.id
users.n = Deal:count{by=deal.buyer}
users.total = deal.amount:sum{by=deal.buyer}
queries.users = User

local orders = Order:with_namespace(tq.namespace('sql.shapes.orders'))
orders.id = order.id
orders.is_bot = order.buyer:is(Bot)
orders.is_user = order.buyer:is(User)
orders.nobuyer = order.buyer:is()
queries.orders = Order

local purchases = Purchase:with_namespace(tq.namespace('sql.shapes.purchases'))
purchases.id = purchase.id
purchases.amount = purchase.amount
queries.cash_big = Purchase:filter(purchase.kind:eq('cash')):filter(purchase.amount:gt(15))
queries.range = Purchase:filter(purchase.amount:gte(10)):filter(purchase.amount:lt(30))

local kinds = Kind:with_namespace(tq.namespace('sql.shapes.kinds'))
kinds.id = kind.id
kinds.title = kind.title
queries.kinds = Kind:filter(kind.id:eq("line1\nline2"))
