local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.User = tq.dimension{key = tq.Integer}
local User = n.User:with_namespace(n)

n.Deal = tq.dimension{key = tq.Integer}
local Deal = n.Deal:with_namespace(n)

Deal:declare("buyer", n.User)
local u = n.User:materialized_as{database = "fixture", table = "XT_USERS"}
u.ID = User.id.key[1]
w.USERS = u
User:require_storage{from = {w.USERS}}
Deal:declare("b2", tq.Number | nil)
local t = n.Deal:materialized_as{database = "fixture", table = "XT_DEALS"}
t.ID = Deal.id.key[1]
t.BUYER = Deal.buyer.id.key[1]
w.DEALS = t
local b = n.Deal:materialized_as{database = "fixture", table = "XT_OPT", optional = true}
local brow = b:row{ID = tq.Integer, S = tq.String}
b.ID = Deal.id.key[1]
b[brow.S] = Deal.id.key[1]
b.B = Deal.b2
w.OPT = b
Deal:require_storage{from = {w.DEALS, w.OPT}}
local o = n.Deal:with_namespace(O)
o.identifier = Deal.id.key[1]
o.b2 = Deal.b2
return o
