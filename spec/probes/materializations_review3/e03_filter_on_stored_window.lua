local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
tq.set_default_namespace(n)
n.User = tq.dimension{key = tq.Integer}
local User = n.User:with_namespace(n)

User:declare("country", tq.String | nil)
User:declare("bot", tq.Bool)
User:declare("manager", n.User | nil)
n.Deal = tq.dimension{key = tq.Integer}
local Deal = n.Deal:with_namespace(n)

Deal:declare("buyer", n.User | nil)
Deal:declare("amount", tq.Number)
Deal:declare("qty", tq.Integer)
Deal:declare("paid", tq.Bool)
Deal:declare("bonus", tq.Number | nil)
User.lifetime = Deal.amount:sum{by = Deal.buyer}
n.Bot = n.User:filter(User.bot)
local Bot = n.Bot:with_namespace(n)
n.Paid = n.Deal:filter(Deal.paid)
local paid = n.Paid:with_namespace(n)
local u = n.User:materialized_as{database = "fixture", table = "R3_USERS"}
u.ID = User.id.key[1]
u.COUNTRY = User.country
u.BOT = User.bot
u.MANAGER_ID = User.manager.id.key[1]
w.USERS = u
User:require_storage{from = {w.USERS}}
local d = n.Deal:materialized_as{database = "fixture", table = "R3_DEALS"}
d.ID = Deal.id.key[1]
d.BUYER_ID = Deal.buyer.id.key[1]
d.AMOUNT = Deal.amount
d.QTY = Deal.qty
d.PAID = Deal.paid
d.BONUS = Deal.bonus
w.DEALS = d
local x = n.Deal:materialized_as{database = "fixture", table = "R3_WIDE"}
x.ID = Deal.id.key[1]
x.AMOUNT = Deal.amount
x.PREV = Deal.amount:lag{partition_by = Deal.buyer, order_by = Deal.id.key[1]}
w.WIDE = x
Deal:require_storage{from = {w.DEALS, w.WIDE}}
n.HasPrev = n.Deal:filter(Deal.amount:lag{partition_by = Deal.buyer, order_by = Deal.id.key[1]}:gt(15))
local o = n.HasPrev:with_namespace(O)
o.identifier = Deal.id.key[1]
o.prev = Deal.amount:lag{partition_by = Deal.buyer, order_by = Deal.id.key[1]}
return o
