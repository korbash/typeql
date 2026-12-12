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
Deal:declare("x", tq.Number)
Deal:declare("y", tq.Number)
Deal:declare("a", tq.Integer | nil)
local t = n.Deal:materialized_as{database = "fixture", table = "XT_DEALS"}
local row = t:row{A = tq.Integer | nil}
t.ID = Deal.id
t.BUYER = Deal.buyer.id
t.A = Deal.a
t[row.A:coalesce(0)] = Deal.x
t[row.A:coalesce(0) * 2 + 1] = Deal.y
w.DEALS = t
Deal:require_storage{from = {w.DEALS}}
local o = n.Deal:with_namespace(O)
o.id = Deal.id
o.a = Deal.a
o.x = Deal.x
o.y = Deal.y
o.c = Deal.y:count{by = Deal.x}:at(Deal.x)
return o
