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
Deal:declare("fee", tq.Number)
local t = n.Deal:materialized_as{database = "fixture", table = "XT_DEALS"}
local row = t:row{G = tq.Integer, E = tq.Integer}
t.ID = Deal.id
t.BUYER = Deal.buyer.id
t[row.G * 1] = Deal.fee
t[row.E + 0] = Deal.fee
w.DEALS = t
Deal:require_storage{from = {w.DEALS}}
O.Rows = n.Deal:filter(Deal.fee:eq(2):or_(Deal.fee:eq(30)))
local o = O.Rows:with_namespace(O)
o.id = Deal.id
o.fee = Deal.fee
o.s = Deal.fee:sum{by = Deal.buyer}:at(Deal.buyer)
return o
