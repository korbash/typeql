local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
tq.set_default_namespace(n)
n.User = tq.dimension{key = tq.Integer}
local User = n.User:with_namespace(n)

User:declare("country", tq.String | nil)
local u0 = n.User:materialized_as{database = "fixture", table = "RV2_USERS"}
u0.ID = User.id.key[1]
u0.COUNTRY = User.country
w.USERS = u0
User:require_storage{from = {w.USERS}}
n.Deal = tq.dimension{key = tq.Integer}
local Deal = n.Deal:with_namespace(n)

Deal:declare("amount", tq.Number)
Deal:declare("note", tq.String | nil)
local d0 = n.Deal:materialized_as{database = "fixture", table = "RV2_DEALS"}
d0.ID = Deal.id.key[1]
d0.AMOUNT = Deal.amount
w.A_DEALS = d0
local d1 = n.Deal:filter(Deal.note:is_not(nil)):materialized_as{database = "fixture", table = "RV2_DEALS_NOTES"}
d1.ID = Deal.id.key[1]
d1.NOTE = Deal.note
w.B_NOTES = d1
local d2 = n.Deal:materialized_as{database = "fixture", table = "RV2_DEALS_W"}
d2.ID = Deal.id.key[1]
d2.NOTE = Deal.note
w.Z_DEALS = d2
Deal:require_storage{from = {w.A_DEALS, w.B_NOTES, w.Z_DEALS}}
-- note outside the part of noted deals follows from its filter (null): {A_DEALS, B_NOTES} ties {A_DEALS, Z_DEALS} and wins by names.
local o = n.Deal:with_namespace(O)
o.identifier = Deal.id.key[1]
o.amount = Deal.amount
o.note = Deal.note
return o
