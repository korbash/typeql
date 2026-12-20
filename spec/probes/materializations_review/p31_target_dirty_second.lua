local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.User = tq.dimension{key = tq.Integer}
local User = n.User:with_namespace(n)

User:declare("country", tq.String | nil)
User:declare("name", tq.String | nil)
User:declare("live", tq.Integer)
n.Deal = tq.dimension{key = tq.Integer}
local Deal = n.Deal:with_namespace(n)

Deal:declare("buyer", n.User | nil)
Deal:declare("amount", tq.Number)
local d = n.Deal:materialized_as{database = "fixture", table = "MR_DEALS"}
d.ID = Deal.id.key[1]
d.BUYER_ID = Deal.buyer.id.key[1]
d.AMOUNT = Deal.amount
w.DEALS = d
Deal:require_storage{from = {w.DEALS}}
local u = n.User:materialized_as{database = "fixture", table = "MR_USERS"}
u.ID = User.id.key[1]
u.COUNTRY = User.country
w.A_USERS = u
local z = n.User:materialized_as{database = "fixture", table = "MR_USERS_DIRTY"}
z.LIVE = User.live
z.ID = User.id.key[1]
z.NAME = User.name
z:with_inverse(function(r) return r:filter(r.LIVE:eq(1)) end)
w.Z_UDIRTY = z
User:require_storage{from = {w.A_USERS, w.Z_UDIRTY}}
local o = n.Deal:with_namespace(O)
o.identifier = Deal.id.key[1]
o.country = Deal.buyer.country
o.name = Deal.buyer.name
return o
