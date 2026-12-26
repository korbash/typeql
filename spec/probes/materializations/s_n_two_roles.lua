local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.User = tq.dimension{key = tq.Integer}
local User = n.User:with_namespace(n)

User:declare("country", tq.String | nil)
n.Deal = tq.dimension{key = tq.Integer}
local Deal = n.Deal:with_namespace(n)

Deal:declare("buyer", n.User | nil)
Deal:declare("amount", tq.Number)
Deal:declare("qty", tq.Integer)
Deal:declare("paid", tq.Bool)
User:declare("manager", n.User | nil)
User.lifetime = Deal.amount:sum{by = Deal.buyer}
local u = n.User:materialized_as{database = "fixture", table = "MS_USERS"}
u.ID = User.id.key[1]
u.COUNTRY = User.country
u.MANAGER_ID = User.manager.id.key[1]
u.LIFETIME = User.lifetime
w.USERS = u
User:require_storage{from = {w.USERS}}
local d = n.Deal:materialized_as{database = "fixture", table = "MS_DEALS"}
d.ID = Deal.id.key[1]
d.BUYER_ID = Deal.buyer.id.key[1]
d.AMOUNT = Deal.amount
d.QTY = Deal.qty
d.PAID = Deal.paid
w.DEALS = d
Deal:require_storage{from = {w.DEALS}}
-- The stored lifetime on the users' own rows and on their managers found
-- by the reference: read in both roles, no grouping.
local o = n.User:with_namespace(O)
o.identifier = User.id.key[1]
o.lifetime = User.lifetime
o.manager_lifetime = User.manager.lifetime
return o
