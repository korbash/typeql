local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.User = tq.dimension()
local User = n.User:with_namespace(n)
User:declare("id", tq.Integer, {inverse = true})
User:declare("country", tq.String | nil)
n.Deal = tq.dimension()
local Deal = n.Deal:with_namespace(n)
Deal:declare("id", tq.Integer, {inverse = true})
Deal:declare("buyer", n.User | nil)
Deal:declare("amount", tq.Number)
Deal:declare("qty", tq.Integer)
Deal:declare("paid", tq.Bool)
local u = n.User:materialized_as{database = "fixture", table = "MS_USERS"}
u.ID = User.id
u.COUNTRY = User.country
w.USERS = u
User:require_storage{from = {w.USERS}}
local d = n.Deal:materialized_as{database = "fixture", table = "MS_DEALS"}
d.ID = Deal.id
d.BUYER_ID = Deal.buyer.id
d.AMOUNT = Deal.amount
d.QTY = Deal.qty
d.PAID = Deal.paid
w.DEALS = d
local x = n.Deal:materialized_as{database = "fixture", table = "MS_DEALS_WIDE"}
x.ID = Deal.id
x.AMOUNT = Deal.amount
x.PREV = Deal.amount:lag{partition_by = Deal.buyer, order_by = Deal.id}
w.DEALS_WIDE = x
Deal:require_storage{from = {w.DEALS, w.DEALS_WIDE}}
-- The previous amount among paid deals is another cell: its window is
-- built over DEALS (buyer and paid), the stored one is read.
local paid = n.Deal:filter(Deal.paid):with_namespace(n)
local o = n.Deal:with_namespace(O)
o.id = Deal.id
o.prev = Deal.amount:lag{partition_by = Deal.buyer, order_by = Deal.id}
o.prev_paid = paid.amount:lag{partition_by = paid.buyer, order_by = paid.id}
return o
