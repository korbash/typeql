local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
tq.set_default_namespace(n)
n.User = tq.dimension{key = tq.Integer}
local User = n.User:with_namespace(n)

User:declare("country", tq.String | nil)
local u0 = n.User:materialized_as{database = "fixture", table = "RV2_USERS"}
u0.ID = User.id.key[1]
u0.COUNTRY = User.country
w.USERS = u0
User:require_storage{from = {w.USERS}}
n.Deal = tq.dimension{key = tq.Integer}
local Deal = n.Deal:with_namespace(n)

Deal:declare("buyer", n.User | nil)
Deal:declare("amount", tq.Number)
Deal:declare("paid", tq.Bool | nil)
local d0 = n.Deal:materialized_as{database = "fixture", table = "RV2_DEALS"}
d0.ID = Deal.id.key[1]
d0.BUYER_ID = Deal.buyer.id.key[1]
d0.AMOUNT = Deal.amount
w.A_DEALS = d0
local d1 = n.Deal:materialized_as{database = "fixture", table = "RV2_DEALS_B"}
d1.ID = Deal.id.key[1]
d1.PAID = Deal.paid
w.B_DEALS = d1
Deal:require_storage{from = {w.A_DEALS, w.B_DEALS}}
local o = n.User:with_namespace(O)
o.identifier = User.id.key[1]
o.paid_total = n.Deal:case{{Deal.paid:eq(true), Deal.amount}}:sum{by = Deal.buyer}:at(n.User)
return o
