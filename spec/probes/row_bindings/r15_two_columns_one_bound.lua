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
-- An expression reading two columns, one of which is also bound directly.
Deal:declare("total", tq.Number)
Deal:declare("q", tq.Number | nil)
local t = n.Deal:materialized_as{database = "fixture", table = "RB_DEALS"}
local row = t:row{AMOUNT = tq.Number | nil, Q = tq.Number | nil}
t.ID = Deal.id
t.BUYER = Deal.buyer.id
t.Q = Deal.q
t[row.AMOUNT:coalesce(0) + row.Q:coalesce(0)] = Deal.total
w.DEALS = t
Deal:with_namespace(n:only{"id", "buyer", "total", "q"}):require_storage{from = {w.DEALS}}
local o = n.Deal:with_namespace(O)
o.id = Deal.id
o.total = Deal.total
o.q = Deal.q
return o
