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
-- An expression on the left and a formula with an explicit inverse on the
-- right: the property is read by the inverse of the expression's value.
Deal:declare("price", tq.Number)
local t = n.Deal:materialized_as{database = "fixture", table = "RB_DEALS"}
local row = t:row{Q = tq.Number | nil}
t.ID = Deal.id
t.BUYER = Deal.buyer.id
t[row.Q:coalesce(0)] = (Deal.price / 4):with_inverse(function(v) return v * 4 end)
w.DEALS = t
Deal:with_namespace(n:only{"id", "buyer", "price"}):require_storage{from = {w.DEALS}}
local o = n.Deal:with_namespace(O)
o.id = Deal.id
o.price = Deal.price
return o
