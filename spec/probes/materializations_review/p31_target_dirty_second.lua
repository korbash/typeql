local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.User = tq.dimension()
local User = n.User:with_namespace(n)
User:declare("id", tq.Integer, {inverse = true})
User:declare("country", tq.String | nil)
User:declare("name", tq.String | nil)
User:declare("live", tq.Integer)
n.Deal = tq.dimension()
local Deal = n.Deal:with_namespace(n)
Deal:declare("id", tq.Integer, {inverse = true})
Deal:declare("buyer", n.User | nil)
Deal:declare("amount", tq.Number)
local d = n.Deal:materialized_as{database = "fixture", table = "MR_DEALS"}
d.ID = Deal.id
d.BUYER_ID = Deal.buyer.id
d.AMOUNT = Deal.amount
w.DEALS = d
Deal:require_storage{from = {w.DEALS}}
local u = n.User:materialized_as{database = "fixture", table = "MR_USERS"}
u.ID = User.id
u.COUNTRY = User.country
w.A_USERS = u
local z = n.User:materialized_as{database = "fixture", table = "MR_USERS_DIRTY"}
z.LIVE = User.live
z.ID = User.id
z.NAME = User.name
z:with_inverse(function(r) return r:filter(r.LIVE:eq(1)) end)
w.Z_UDIRTY = z
User:require_storage{from = {w.A_USERS, w.Z_UDIRTY}}
local o = n.Deal:with_namespace(O)
o.id = Deal.id
o.country = Deal.buyer.country
o.name = Deal.buyer.name
return o
