local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.User = tq.dimension{key = tq.Integer}
local User = n.User:with_namespace(n)
User.identifier = User.id.key[1]
n.Deal = tq.dimension{key = tq.Integer}
local Deal = n.Deal:with_namespace(n)
Deal.identifier = Deal.id.key[1]
Deal:declare("buyer", n.User)
Deal:declare("amount", tq.Number)
Deal:declare("channel", tq.String | nil)
local u = n.User:materialized_as{database = "fixture", table = "RB_USERS"}
u.ID = User.id.key[1]
w.USERS = u
User:require_storage{from = {w.USERS}}
-- An expression reading two columns, one of which is also bound directly.
Deal:declare("total", tq.Number)
Deal:declare("q", tq.Number | nil)
local t = n.Deal:materialized_as{database = "fixture", table = "RB_DEALS"}
local row = t:row{AMOUNT = tq.Number | nil, Q = tq.Number | nil}
t.ID = Deal.id.key[1]
t.BUYER = Deal.buyer.id.key[1]
t.Q = Deal.q
t[row.AMOUNT:coalesce(0) + row.Q:coalesce(0)] = Deal.total
w.DEALS = t
Deal:with_namespace(n:only{"identifier", "buyer", "total", "q"}):require_storage{from = {w.DEALS}}
local o = n.Deal:with_namespace(O)
o.identifier = Deal.id.key[1]
o.total = Deal.total
o.q = Deal.q
return o
