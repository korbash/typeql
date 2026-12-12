local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
tq.set_default_namespace(n)
n.User = tq.dimension()
local User = n.User:with_namespace(n)
User:declare("id", tq.Integer, {inverse = true})
User:declare("country", tq.String | nil)
local u0 = n.User:materialized_as{database = "fixture", table = "RV2_USERS"}
u0.ID = User.id
u0.COUNTRY = User.country
w.USERS = u0
User:require_storage{from = {w.USERS}}
n.Deal = tq.dimension()
local Deal = n.Deal:with_namespace(n)
Deal:declare("id", tq.Integer, {inverse = true})
Deal:declare("amount", tq.Number)
Deal:declare("paid", tq.Bool | nil)
Deal:declare("bonus", tq.Number | nil)
local d0 = n.Deal:materialized_as{database = "fixture", table = "RV2_DEALS"}
d0.ID = Deal.id
d0.AMOUNT = Deal.amount
w.A_DEALS = d0
local d1 = n.Deal:materialized_as{database = "fixture", table = "RV2_DEALS_B"}
d1.ID = Deal.id
d1.PAID = Deal.paid
w.B_DEALS = d1
local d2 = n.Deal:materialized_as{database = "fixture", table = "RV2_DEALS_OPT", optional = true}
d2.ID = Deal.id
d2.BONUS = Deal.bonus
w.C_OPT = d2
Deal:require_storage{from = {w.A_DEALS, w.B_DEALS, w.C_OPT}}
local o = n.Deal:with_namespace(O)
o.id = Deal.id
o.x = n.Deal:case{{Deal.paid:eq(true), Deal.amount}, default = Deal.bonus}
return o
