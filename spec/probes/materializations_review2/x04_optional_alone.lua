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
Deal:declare("bonus", tq.Number | nil)
local d0 = n.Deal:materialized_as{database = "fixture", table = "RV2_DEALS_OPT", optional = true}
d0.ID = Deal.id
d0.BONUS = Deal.bonus
w.OPT = d0
Deal:require_storage{from = {w.OPT}}
local o = n.Deal:with_namespace(O)
o.id = Deal.id
o.bonus = Deal.bonus
return o
