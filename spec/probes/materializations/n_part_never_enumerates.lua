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
local u = n.User:materialized_as{database = "fixture", table = "MZ_USERS"}
u.ID = User.id.key[1]
u.COUNTRY = User.country
w.USERS = u
User:require_storage{from = {w.USERS}}
local a = n.Deal:filter(Deal.note:is_not(nil)):materialized_as{database = "fixture", table = "MZ_NOTES"}
a.ID = Deal.id.key[1]
a.NOTE = Deal.note
w.A_NOTES = a
local d = n.Deal:materialized_as{database = "fixture", table = "MZ_DEALS"}
d.ID = Deal.id.key[1]
d.AMOUNT = Deal.amount
w.DEALS = d
-- The part A_NOTES stores note (null outside the part by its filter) but
-- enumerates only its part: DEALS enumerates, A_NOTES is joined on the left.
Deal:require_storage{from = {w.A_NOTES, w.DEALS}}
local o = n.Deal:with_namespace(O)
o.identifier = Deal.id.key[1]
o.note = Deal.note
return o
