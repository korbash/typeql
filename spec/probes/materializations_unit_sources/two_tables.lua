local n = tq.namespace("n")
local w = tq.namespace("w")
tq.use(n)
tq.set_default_namespace(n)

n.User = tq.dimension()
local User = n.User:with_namespace(n)
User:declare("id", tq.Integer, {inverse = true})
local u = n.User:materialized_as{database = "fixture", table = "R_USERS"}
u.ID = User.id
w.USERS = u
User:require_storage{from = {w.USERS}}

n.Deal = tq.dimension()
local Deal = n.Deal:with_namespace(n)
Deal:declare("id", tq.Integer, {inverse = true})
Deal:declare("amount", tq.Number | nil)
Deal:declare("paid", tq.Bool)
local d = n.Deal:materialized_as{database = "fixture", table = "R_DEALS"}
d.ID = Deal.id
d.AMOUNT = Deal.amount
d.PAID = Deal.paid
w.DEALS = d
Deal:require_storage{from = {w.DEALS}}

n.Paid = n.Deal:filter(Deal.paid)
local Paid = n.Paid:with_namespace(n)
local t = tq.Unit:materialized_as{database = "fixture", table = "R_TOTAL"}
t.TOTAL = Deal.amount:sum{}
w.TOTAL = t
local p = tq.Unit:materialized_as{database = "fixture", table = "R_TOTAL_P"}
p.PAID_TOTAL = Paid.amount:sum{}
w.PAID = p
tq.Unit:require_storage{from = {w.TOTAL, w.PAID}}

local o = n.User:with_namespace(tq.file_namespace("output"))
o.id = User.id
o.all = Deal.amount:sum{}:at(tq.unit)
o.paid = Paid.amount:sum{}:at(tq.unit)
return o
