local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.User = tq.dimension()
local User = n.User:with_namespace(n)
User:declare("id", tq.Integer, {inverse = true})
User:declare("country", tq.String | nil)
n.Deal = tq.dimension()
local Deal = n.Deal:with_namespace(n)
Deal:declare("id", tq.Integer, {inverse = true})
Deal:declare("buyer", n.User | nil)
Deal:declare("amount", tq.Number)
Deal:declare("qty", tq.Integer)
Deal:declare("paid", tq.Bool)
User.lifetime = Deal.amount:sum{by = Deal.buyer}
local u = n.User:materialized_as{database = "fixture", table = "MS_USERS"}
u.ID = User.id
u.COUNTRY = User.country
u.LIFETIME = User.lifetime
w.USERS = u
User:require_storage{from = {w.USERS}}
local d = n.Deal:materialized_as{database = "fixture", table = "MS_DEALS"}
d.ID = Deal.id
d.BUYER_ID = Deal.buyer.id
d.AMOUNT = Deal.amount
d.QTY = Deal.qty
d.PAID = Deal.paid
w.DEALS = d
Deal:require_storage{from = {w.DEALS}}
-- The stored lifetime is read from USERS; the same aggregate read directly
-- on users 1 and 2 restricts its stage to them and is computed there.
n.Early = n.User:filter(User.id:lt(3))
local o = n.Early:with_namespace(O)
o.id = User.id
o.lifetime = User.lifetime
o.total = Deal.amount:sum{by = Deal.buyer}:at(n.User)
return o
