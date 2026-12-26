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
Deal:declare("paid", tq.Bool | nil)
local u = n.User:materialized_as{database = "fixture", table = "MZ_USERS"}
u.ID = User.id.key[1]
u.COUNTRY = User.country
w.USERS = u
User:require_storage{from = {w.USERS}}
local d = n.Deal:materialized_as{database = "fixture", table = "MZ_DEALS"}
d.ID = Deal.id.key[1]
d.BUYER_ID = Deal.buyer.id.key[1]
d.AMOUNT = Deal.amount
w.DEALS = d
local x = n.Deal:materialized_as{database = "fixture", table = "MZ_DEALS_WIDE"}
x.ID = Deal.id.key[1]
x.AMOUNT = Deal.amount
x.NOTE = Deal.note
w.DEALS_WIDE = x
local p = n.Deal:materialized_as{database = "fixture", table = "MZ_DEALS_X"}
p.ID = Deal.id.key[1]
p.PAID = Deal.paid
p.NOTE = Deal.note
w.DEALS_X = p
-- Three tables of the whole set: amount in DEALS and DEALS_WIDE, note in
-- DEALS_WIDE and DEALS_X, paid only in DEALS_X.
Deal:require_storage{from = {w.DEALS_X, w.DEALS_WIDE, w.DEALS}}
local o = n.Deal:with_namespace(O)
o.identifier = Deal.id.key[1]
o.amount = Deal.amount
o.paid = Deal.paid
o.note = Deal.note
return o
