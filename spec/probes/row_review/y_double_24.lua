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
Deal:declare("e", tq.Number)
local t = n.Deal:materialized_as{database = "fixture", table = "XT_DEALS"}
t.ID = Deal.id
t.BUYER = Deal.buyer.id
t.E = Deal.e
w.DEALS = t
Deal:require_storage{from = {w.DEALS}}
local v = Deal.e
for i = 1, 24 do v = v + v end
Deal.x = v
local o = n.Deal:with_namespace(O)
o.id = Deal.id
return o
