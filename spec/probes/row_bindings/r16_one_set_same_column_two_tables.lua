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
Deal:declare("amount", tq.Number)
Deal:declare("channel", tq.String | nil)
local u = n.User:materialized_as{database = "fixture", table = "RB_USERS"}
u.ID = User.id
w.USERS = u
User:require_storage{from = {w.USERS}}
local t = n.Deal:materialized_as{database = "fixture", table = "RB_DEALS"}
local row = t:row{AMOUNT = tq.Number | nil, CHANNEL = tq.String | nil, IS_WAP = tq.Bool, Q = tq.Number | nil}
t.ID = Deal.id
t.BUYER = Deal.buyer.id
t[row.AMOUNT:coalesce(0)] = Deal.amount
t[n.Deal:case{{row.IS_WAP, "wap"}, {row.CHANNEL:is(""), nil}, default = row.CHANNEL:lower()}] = Deal.channel
w.DEALS = t
-- Two tables of one set with a column AMOUNT of different meaning and type:
-- each slot reads the AMOUNT of its own table.
Deal:declare("fee", tq.Number)
local f = n.Deal:materialized_as{database = "fixture", table = "RB_FEES"}
local frow = f:row{AMOUNT = tq.Number}
f.ID = Deal.id
f[frow.AMOUNT * 10] = Deal.fee
w.FEES = f
Deal:require_storage{from = {w.DEALS, w.FEES}}
local o = n.Deal:with_namespace(O)
o.id = Deal.id
o.amount = Deal.amount
o.fee = Deal.fee
return o
