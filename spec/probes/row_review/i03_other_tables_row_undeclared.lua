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
Deal:declare("fee2", tq.Number)
local t = n.Deal:materialized_as{database = "fixture", table = "XT_DEALS"}
local trow = t:row{E = tq.Integer}
t.ID = Deal.id.key[1]
t.BUYER = Deal.buyer.id.key[1]
w.DEALS = t
local a = n.Deal:materialized_as{database = "fixture", table = "XT_FEES"}
local arow = a:row{AMOUNT = tq.Number}
a.ID = Deal.id.key[1]
a[trow.E * 1] = Deal.fee
w.FEES = a
Deal:require_storage{from = {w.DEALS, w.FEES}}
local o = n.Deal:with_namespace(O)
o.identifier = Deal.id.key[1]
o.fee = Deal.fee
return o
