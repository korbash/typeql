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
Deal:declare("fee2", tq.Number)
local t = n.Deal:materialized_as{database = "fixture", table = "XT_DEALS"}
t.ID = Deal.id
t.BUYER = Deal.buyer.id
w.DEALS = t
local a = n.Deal:materialized_as{database = "fixture", table = "XT_FEES"}
local arow = a:row{AMOUNT = tq.Number}
a.ID = Deal.id
a[arow.AMOUNT * 1] = Deal.fee
w.FEES = a
local b = n.Deal:materialized_as{database = "fixture", table = "XT_FEES2"}
local brow = b:row{AMOUNT = tq.Number | nil}
b.ID = Deal.id
b[arow.AMOUNT * 1] = Deal.fee2
w.FEES2 = b
Deal:require_storage{from = {w.DEALS, w.FEES, w.FEES2}}
O.Rows = n.Deal:filter(Deal.fee2:is(nil))
local o = O.Rows:with_namespace(O)
o.id = Deal.id
o.c = Deal.fee2:count{by = Deal.buyer}:at(Deal.buyer)
return o
