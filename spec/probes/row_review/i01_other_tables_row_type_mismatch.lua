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
t.ID = Deal.id.key[1]
t.BUYER = Deal.buyer.id.key[1]
w.DEALS = t
local a = n.Deal:materialized_as{database = "fixture", table = "XT_FEES"}
local arow = a:row{AMOUNT = tq.Number}
a.ID = Deal.id.key[1]
a[arow.AMOUNT * 1] = Deal.fee
w.FEES = a
local b = n.Deal:materialized_as{database = "fixture", table = "XT_FEES2"}
local brow = b:row{AMOUNT = tq.Number | nil}
b.ID = Deal.id.key[1]
b[arow.AMOUNT * 1] = Deal.fee2
w.FEES2 = b
Deal:require_storage{from = {w.DEALS, w.FEES, w.FEES2}}
local o = n.Deal:with_namespace(O)
o.identifier = Deal.id.key[1]
o.fee = Deal.fee
o.fee2 = Deal.fee2
o.n2 = Deal.fee2:is(nil)
return o
