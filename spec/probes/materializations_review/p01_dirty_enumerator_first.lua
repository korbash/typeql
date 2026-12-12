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
local a = n.Deal:materialized_as{database = "fixture", table = "MR_DEALS_DIRTY"}
a.ID = Deal.id
a.BUYER_ID = Deal.buyer.id
a.AMOUNT = Deal.amount
a.NOTE = tq.unused
a.LIVE = Deal.live
a:with_inverse(function(r) return r:filter(r.LIVE:eq(1)) end)
w.A_DIRTY = a
local b = n.Deal:materialized_as{database = "fixture", table = "MR_DEALS"}
b.ID = Deal.id
b.NOTE = Deal.note
w.B_CLEAN = b
-- The first enumerator by name has rows that are not facts (LIVE = 0, one
-- with the id of deal 1); note is only in the clean second table.
Deal:require_storage{from = {w.A_DIRTY, w.B_CLEAN}}
local o = n.Deal:with_namespace(O)
o.id = Deal.id
o.amount = Deal.amount
o.note = Deal.note
return o
