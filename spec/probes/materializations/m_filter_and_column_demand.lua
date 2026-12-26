local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.User = tq.dimension{key = tq.Integer}
local User = n.User:with_namespace(n)

User:declare("country", tq.String | nil)
n.Deal = tq.dimension{key = tq.Integer}
local Deal = n.Deal:with_namespace(n)

Deal:declare("amount", tq.Number)
Deal:declare("note", tq.String | nil)
Deal:declare("paid", tq.Bool | nil)
local u = n.User:materialized_as{database = "fixture", table = "MZ_USERS"}
u.ID = User.id.key[1]
u.COUNTRY = User.country
w.USERS = u
User:require_storage{from = {w.USERS}}
local a = n.Deal:materialized_as{database = "fixture", table = "MZ_DEALS"}
a.ID = Deal.id.key[1]
a.AMOUNT = Deal.amount
a.PAID = Deal.paid
w.A_PAID = a
local b = n.Deal:materialized_as{database = "fixture", table = "MZ_DEALS_WIDE"}
b.ID = Deal.id.key[1]
b.NOTE = Deal.note
w.B_NOTES = b
local c = n.Deal:materialized_as{database = "fixture", table = "MZ_DEALS_X"}
c.ID = Deal.id.key[1]
c.PAID = Deal.paid
c.NOTE = Deal.note
w.C_BOTH = c
-- paid is read in the filter predicate, note in a column: C_BOTH stores
-- both and enumerates, one read; A_PAID and B_NOTES together cost two.
Deal:require_storage{from = {w.A_PAID, w.B_NOTES, w.C_BOTH}}
n.Paid = n.Deal:filter(Deal.paid:eq(true))
local o = n.Paid:with_namespace(O)
o.identifier = Deal.id.key[1]
o.note = Deal.note
return o
