local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
tq.set_default_namespace(n)
n.User = tq.dimension()
local User = n.User:with_namespace(n)
User:declare("id", tq.Integer, {inverse = true})
User:declare("country", tq.String | nil)
local u0 = n.User:materialized_as{database = "fixture", table = "RV2_USERS"}
u0.ID = User.id
u0.COUNTRY = User.country
w.USERS = u0
User:require_storage{from = {w.USERS}}
n.Deal = tq.dimension()
local Deal = n.Deal:with_namespace(n)
Deal:declare("id", tq.Integer, {inverse = true})
Deal:declare("amount", tq.Number)
Deal:declare("note", tq.String | nil)
Deal:declare("paid", tq.Bool | nil)
local d0 = n.Deal:materialized_as{database = "fixture", table = "RV2_DEALS"}
d0.ID = Deal.id
d0.AMOUNT = Deal.amount
d0.PAID = Deal.paid
w.A_DEALS = d0
local d1 = n.Deal:filter(Deal.paid:eq(true)):materialized_as{database = "fixture", table = "RV2_DEALS_PAID"}
d1.ID = Deal.id
d1.NOTE = Deal.note
w.B_PAID = d1
local d2 = n.Deal:materialized_as{database = "fixture", table = "RV2_DEALS_W"}
d2.ID = Deal.id
d2.NOTE = Deal.note
w.Z_DEALS = d2
Deal:require_storage{from = {w.A_DEALS, w.B_PAID, w.Z_DEALS}}
-- note is in the part table of paid deals and in Z_DEALS (whole). Outside the part note does not follow
-- from the filter, so B_PAID is not an implementation of note on all of Deal: {A_DEALS, Z_DEALS} is the only cover.
local o = n.Deal:with_namespace(O)
o.id = Deal.id
o.amount = Deal.amount
o.note = Deal.note
return o
