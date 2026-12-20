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
Deal:declare("fee", tq.Number)
local t = n.Deal:materialized_as{database = "fixture", table = "XT_DEALS"}
local row = t:row{G = tq.Integer, E = tq.Integer}
t.ID = Deal.id.key[1]
t.BUYER = Deal.buyer.id.key[1]
t[row.G * 1] = Deal.fee
t[row.E + 0] = Deal.fee
w.DEALS = t
Deal:require_storage{from = {w.DEALS}}
O.Rows = n.Deal:filter(Deal.fee:eq(2):or_(Deal.fee:eq(30)))
local o = O.Rows:with_namespace(O)
o.identifier = Deal.id.key[1]
o.fee = Deal.fee
o.s = Deal.fee:sum{by = Deal.buyer}:at(Deal.buyer)
return o
