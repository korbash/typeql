local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.User = tq.dimension()
local User = n.User:with_namespace(n)
User:declare("id", tq.Integer, {inverse = true})
n.Deal = tq.dimension()
local Deal = n.Deal:with_namespace(n)
Deal:declare("id", tq.Integer, {inverse = true})
Deal:declare("buyer", n.User)
local u = n.User:materialized_as{database = "fixture", table = "XT_USERS"}
u.ID = User.id
w.USERS = u
User:require_storage{from = {w.USERS}}
Deal:declare("b2", tq.Number | nil)
local t = n.Deal:materialized_as{database = "fixture", table = "XT_DEALS"}
t.ID = Deal.id
t.BUYER = Deal.buyer.id
w.DEALS = t
local b = n.Deal:materialized_as{database = "fixture", table = "XT_OPT", optional = true}
local brow = b:row{ID = tq.Integer, S = tq.String}
b.ID = Deal.id
b[brow.S] = Deal.id
b.B = Deal.b2
w.OPT = b
Deal:require_storage{from = {w.DEALS, w.OPT}}
local o = n.Deal:with_namespace(O)
o.id = Deal.id
o.b2 = Deal.b2
return o
