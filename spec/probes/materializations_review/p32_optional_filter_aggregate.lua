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
Deal:declare("bonus", tq.Number | nil)
local u = n.User:materialized_as{database = "fixture", table = "MR_USERS"}
u.ID = User.id.key[1]
u.COUNTRY = User.country
w.USERS = u
User:require_storage{from = {w.USERS}}
local d = n.Deal:materialized_as{database = "fixture", table = "MR_DEALS"}
d.ID = Deal.id.key[1]
d.BUYER_ID = Deal.buyer.id.key[1]
d.AMOUNT = Deal.amount
w.DEALS = d
local s = n.Deal:materialized_as{database = "fixture", table = "MR_DEALS_OPT", optional = true}
s.ID = Deal.id.key[1]
s.NOTE = tq.unused
s.BONUS = Deal.bonus
w.A_OPT = s
Deal:require_storage{from = {w.DEALS, w.A_OPT}}
local bonused = n.Deal:filter(Deal.bonus:is_not(nil)):with_namespace(n)
local o = n.User:with_namespace(O)
o.identifier = User.id.key[1]
o.bonused = n.Deal:filter(Deal.bonus:is_not(nil)):count{by = bonused.buyer}:at(n.User)
o.bonus = Deal.bonus:sum{by = Deal.buyer}:at(n.User)
o.deals = n.Deal:count{by = Deal.buyer}:at(n.User)
return o
