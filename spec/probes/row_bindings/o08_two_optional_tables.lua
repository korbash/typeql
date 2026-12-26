local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.User = tq.dimension{key = tq.Integer}
local User = n.User:with_namespace(n)

n.Deal = tq.dimension{key = tq.Integer}
local Deal = n.Deal:with_namespace(n)

Deal:declare("buyer", n.User)
Deal:declare("amount", tq.Number)
Deal:declare("channel", tq.String | nil)
local u = n.User:materialized_as{database = "fixture", table = "RB_USERS"}
u.ID = User.id.key[1]
w.USERS = u
User:require_storage{from = {w.USERS}}
local t = n.Deal:materialized_as{database = "fixture", table = "RB_DEALS"}
local row = t:row{AMOUNT = tq.Number | nil, CHANNEL = tq.String | nil, IS_WAP = tq.Bool, Q = tq.Number | nil}
t.ID = Deal.id.key[1]
t.BUYER = Deal.buyer.id.key[1]
t[row.AMOUNT:coalesce(0)] = Deal.amount
t[n.Deal:case{{row.IS_WAP, "wap"}, {row.CHANNEL:is(""), nil}, default = row.CHANNEL:lower()}] = Deal.channel
w.DEALS = t
-- Two optional tables of one set.
Deal:declare("bonus", tq.Number)
Deal:declare("c", tq.Number)
local b = n.Deal:materialized_as{database = "fixture", table = "RB_OPT", optional = true}
local brow = b:row{B = tq.Number}
b.ID = Deal.id.key[1]
b[brow.B:coalesce(0)] = Deal.bonus
w.OPT = b
local c = n.Deal:materialized_as{database = "fixture", table = "RB_OPT2", optional = true}
local crow = c:row{C = tq.Number}
c.ID = Deal.id.key[1]
c[crow.C:coalesce(0)] = Deal.c
w.OPT2 = c
Deal:require_storage{from = {w.DEALS, w.OPT, w.OPT2}}
local o = n.Deal:with_namespace(O)
o.identifier = Deal.id.key[1]
o.bonus = Deal.bonus
o.c = Deal.c
return o
