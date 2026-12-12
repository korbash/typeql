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
local u = n.User:materialized_as{database = "fixture", table = "MZ_USERS"}
u.ID = User.id
u.COUNTRY = User.country
w.USERS = u
User:require_storage{from = {w.USERS}}
local d = n.Deal:materialized_as{database = "fixture", table = "MZ_DEALS"}
d.ID = Deal.id
d.BUYER_ID = Deal.buyer.id
d.AMOUNT = Deal.amount
d.NOTE = Deal.note
w.DEALS = d
local s = n.Deal:materialized_as{database = "fixture", table = "MZ_OPT_NOTES", optional = true}
s.ID = Deal.id
s.NOTE = Deal.note
w.A_NOTES = s
-- note is stored in the table of the whole set and in an optional table that
-- is first by name: the optional table lists no facts, DEALS enumerates them
-- and stores note.
Deal:require_storage{from = {w.DEALS, w.A_NOTES}}
local o = n.Deal:with_namespace(O)
o.id = Deal.id
o.note = Deal.note
return o
