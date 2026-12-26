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
Deal:declare("note", tq.String | nil)
Deal:declare("live", tq.Integer)
local u = n.User:materialized_as{database = "fixture", table = "MR_USERS"}
u.ID = User.id.key[1]
u.COUNTRY = User.country
w.USERS = u
User:require_storage{from = {w.USERS}}
local a = n.Deal:materialized_as{database = "fixture", table = "MR_DEALS"}
a.ID = Deal.id.key[1]
a.NOTE = Deal.note
w.A_CLEAN = a
local z = n.Deal:materialized_as{database = "fixture", table = "MR_DEALS_DIRTY"}
z.ID = Deal.id.key[1]
z.BUYER_ID = Deal.buyer.id.key[1]
z.AMOUNT = Deal.amount
z.NOTE = tq.unused
z.LIVE = Deal.live
z:with_inverse(function(r) return r:filter(r.LIVE:eq(1)) end)
w.Z_DIRTY = z
-- amount and buyer only in the dirty second table: the ghost row (1, buyer 4,
-- 999) and row 6 are not facts.
Deal:require_storage{from = {w.A_CLEAN, w.Z_DIRTY}}
local o = n.User:with_namespace(O)
o.identifier = User.id.key[1]
o.total = Deal.amount:sum{by = Deal.buyer}:at(n.User)
o.deals = n.Deal:count{by = Deal.buyer}:at(n.User)
return o
