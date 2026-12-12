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
Deal:declare("buyer", n.User | nil)
Deal:declare("amount", tq.Number)
Deal:declare("live", tq.Integer)
local d0 = n.Deal:materialized_as{database = "fixture", table = "RV2_DEALS_DIRTY"}
d0.ID = Deal.id
d0.BUYER_ID = Deal.buyer.id
d0.AMOUNT = Deal.amount
d0.LIVE = Deal.live
d0:with_inverse(function(r) return r:filter(r.LIVE:eq(1)) end)
w.A_DIRTY = d0
local d1 = n.Deal:materialized_as{database = "fixture", table = "RV2_DEALS"}
d1.ID = Deal.id
d1.BUYER_ID = Deal.buyer.id
d1.AMOUNT = Deal.amount
w.B_CLEAN = d1
Deal:require_storage{from = {w.A_DIRTY, w.B_CLEAN}}
local o = n.User:with_namespace(O)
o.id = User.id
o.total = Deal.amount:sum{by = Deal.buyer}:at(n.User)
o.deals = n.Deal:count{by = Deal.buyer}:at(n.User)
return o
