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
Deal:declare("amount", tq.Number)
Deal:declare("bonus", tq.Number | nil)
local t = n.Deal:materialized_as{database = "fixture", table = "XT_DEALS"}
local row = t:row{AMOUNT = tq.Number | nil}
t.ID = Deal.id.key[1]
t.BUYER = Deal.buyer.id.key[1]
t[row.AMOUNT:coalesce(0)] = Deal.amount
w.DEALS = t
n.Bonused = n.Deal:filter(Deal.bonus:is_not(nil))
local b = n.Bonused:materialized_as{database = "fixture", table = "XT_BONUS"}
local brow = b:row{B = tq.Number | nil}
b.ID = Deal.id.key[1]
b[n.Bonused:case{{brow.B:gt(45), 100}, default = 7}] = Deal.bonus
w.BONUS = b
Deal:require_storage{from = {w.DEALS, w.BONUS}}
--@bonus_ca
local o = n.User:with_namespace(O)
o.identifier = User.id.key[1]
o.c = Deal.bonus:count{by = Deal.buyer}:at(n.User)
o.s = Deal.bonus:sum{by = Deal.buyer}:at(n.User)
o.mn = Deal.bonus:min{by = Deal.buyer}:at(n.User)
o.nd = n.Deal:count{by = Deal.buyer}:at(n.User)
return o
