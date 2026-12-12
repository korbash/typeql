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
Deal:declare("x", tq.Integer)
local t = n.Deal:materialized_as{database = "fixture", table = "XT_DEALS"}
local row = t:row{A = tq.Integer | nil}
t.ID = Deal.id
t.BUYER = Deal.buyer.id
t[n.Deal:case{{row.A:is_not(nil), row.A}, default = 0}] = Deal.x
w.DEALS = t
Deal:require_storage{from = {w.DEALS}}
local o = n.Deal:with_namespace(O)
o.id = Deal.id
o.x = Deal.x
return o
