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
-- A parse the column type promises on a missing row (all NULL) does not
-- fail the query.
Deal:declare("tn", tq.Number)
local b = n.Deal:materialized_as{database = "fixture", table = "RB_OPT", optional = true}
local brow = b:row{T = tq.String(tq.Number)}
b.ID = Deal.id.key[1]
b[brow.T:to_number():coalesce(0)] = Deal.tn
w.OPT = b
Deal:require_storage{from = {w.DEALS, w.OPT}}
local o = n.Deal:with_namespace(O)
o.identifier = Deal.id.key[1]
o.tn = Deal.tn
return o
