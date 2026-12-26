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

Deal:declare("amount", tq.Number)
Deal:declare("bonus", tq.Number | nil)
Deal:declare("note", tq.String | nil)
local d0 = n.Deal:materialized_as{database = "fixture", table = "RV2_DEALS"}
d0.ID = Deal.id.key[1]
d0.AMOUNT = Deal.amount
d0.NOTE = Deal.note
w.A_DEALS = d0
local d1 = n.Deal:materialized_as{database = "fixture", table = "RV2_DEALS_OPT", optional = true}
d1.ID = Deal.id.key[1]
d1.BONUS = Deal.bonus
d1.NOTE = Deal.note
w.OPT = d1
Deal:require_storage{from = {w.A_DEALS, w.OPT}}
n.Big = n.Deal:filter(Deal.bonus:gt(1))
local o = n.Big:with_namespace(O)
o.identifier = Deal.id.key[1]
o.bonus = Deal.bonus
o.note = Deal.note
return o
