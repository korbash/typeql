local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.User = tq.dimension{key = tq.Integer}
local User = n.User:with_namespace(n)

User:declare("country", tq.String | nil)
n.Deal = tq.dimension{key = tq.Integer}
local Deal = n.Deal:with_namespace(n)

Deal:declare("buyer", n.User | nil)
Deal:declare("amount", tq.Number)
Deal:declare("qty", tq.Integer)
Deal:declare("paid", tq.Bool)
local u = n.User:materialized_as{database = "fixture", table = "MS_USERS"}
u.ID = User.id.key[1]
u.COUNTRY = User.country
w.USERS = u
User:require_storage{from = {w.USERS}}
local d = n.Deal:materialized_as{database = "fixture", table = "MS_DEALS"}
d.ID = Deal.id.key[1]
d.BUYER_ID = Deal.buyer.id.key[1]
d.AMOUNT = Deal.amount
d.QTY = Deal.qty
d.PAID = Deal.paid
w.DEALS = d
local x = n.Deal:materialized_as{database = "fixture", table = "MS_DEALS_WIDE"}
x.ID = Deal.id.key[1]
x.AMOUNT = Deal.amount
x.BUYER_ID = Deal.buyer.id.key[1]
x.COUNTRY = Deal.buyer.country
x.PREV = Deal.amount:lag{partition_by = Deal.buyer, order_by = Deal.id.key[1]}
w.DEALS_WIDE = x
Deal:require_storage{from = {w.DEALS, w.DEALS_WIDE}}
local prev = Deal.amount:lag{partition_by = Deal.buyer, order_by = Deal.id.key[1]}
-- A stored window as the operand of another window: one window over
-- DEALS_WIDE, PREV read from it. Deal 6: the previous deal of buyer 1 is 4,
-- whose previous amount is 10.
local o = n.Deal:with_namespace(O)
o.identifier = Deal.id.key[1]
o.prev_prev = prev:lag{partition_by = Deal.buyer, order_by = Deal.id.key[1]}
return o
