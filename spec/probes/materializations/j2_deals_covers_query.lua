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
local u = n.User:materialized_as{database = "fixture", table = "MZ_USERS"}
u.ID = User.id.key[1]
u.COUNTRY = User.country
w.USERS = u
User:require_storage{from = {w.USERS}}
local d = n.Deal:materialized_as{database = "fixture", table = "MZ_DEALS"}
d.ID = Deal.id.key[1]
d.BUYER_ID = Deal.buyer.id.key[1]
d.AMOUNT = Deal.amount
w.Z_DEALS = d
local x = n.Deal:materialized_as{database = "fixture", table = "MZ_DEALS_WIDE"}
x.ID = Deal.id.key[1]
x.AMOUNT = Deal.amount
x.NOTE = Deal.note
w.A_WIDE = x
-- The wide table is first by name now; the query reads amount and the
-- buyer's id, which only Z_DEALS covers together: one read of it.
Deal:require_storage{from = {w.A_WIDE, w.Z_DEALS}}
local o = n.Deal:with_namespace(O)
o.identifier = Deal.id.key[1]
o.amount = Deal.amount
o.buyer_id = Deal.buyer.id.key[1]
return o
