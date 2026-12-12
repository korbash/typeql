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
-- A property with one value for the whole table, without a column.
Deal:declare("origin", tq.String)
local t = n.Deal:materialized_as{database = "fixture", table = "RB_DEALS"}
t.ID = Deal.id
t.BUYER = Deal.buyer.id
t[tq.value(tq.String, "dwh")] = Deal.origin
w.DEALS = t
Deal:with_namespace(n:only{"id", "buyer", "origin"}):require_storage{from = {w.DEALS}}
local o = n.Deal:with_namespace(O)
o.id = Deal.id
o.origin = Deal.origin
return o
