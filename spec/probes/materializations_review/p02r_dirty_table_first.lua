local n = tq.namespace("n")
local w = tq.namespace("w")
local O = tq.file_namespace("output")
tq.use(n)
n.User = tq.dimension()
local User = n.User:with_namespace(n)
User:declare("id", tq.Integer, {inverse = true})
User:declare("country", tq.String | nil)
n.Deal = tq.dimension()
local Deal = n.Deal:with_namespace(n)
Deal:declare("id", tq.Integer, {inverse = true})
Deal:declare("buyer", n.User | nil)
Deal:declare("amount", tq.Number)
Deal:declare("note", tq.String | nil)
Deal:declare("live", tq.Integer)
local u = n.User:materialized_as{database = "fixture", table = "MR_USERS"}
u.ID = User.id
u.COUNTRY = User.country
w.USERS = u
User:require_storage{from = {w.USERS}}
local a = n.Deal:materialized_as{database = "fixture", table = "MR_DEALS"}
a.ID = Deal.id
a.BUYER_ID = Deal.buyer.id
a.AMOUNT = Deal.amount
w.B_CLEAN = a
local z = n.Deal:materialized_as{database = "fixture", table = "MR_DEALS_DIRTY"}
z.ID = Deal.id
z.NOTE = Deal.note
z.LIVE = Deal.live
z:with_inverse(function(r) return r:filter(r.LIVE:eq(1)) end)
w.A_DIRTY = z
-- note only in the second table by name, which has rows that are not facts:
-- (1, "ghost") shares the id of deal 1 and must not be joined.
Deal:require_storage{from = {w.B_CLEAN, w.A_DIRTY}}
local o = n.Deal:with_namespace(O)
o.id = Deal.id
o.amount = Deal.amount
o.note = Deal.note
return o
