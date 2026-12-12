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
Deal:declare("amount", tq.Number)
Deal:declare("note", tq.String | nil)
local u = n.User:materialized_as{database = "fixture", table = "MZ_USERS"}
u.ID = User.id
u.COUNTRY = User.country
w.USERS = u
User:require_storage{from = {w.USERS}}
local d = n.Deal:materialized_as{database = "fixture", table = "MZ_DEALS"}
d.ID = Deal.id
d.AMOUNT = Deal.amount
w.DEALS = d
local s = n.Deal:materialized_as{database = "fixture", table = "MZ_OPT_NOTES", optional = true}
s.ID = Deal.id
s.NOTE = Deal.note
w.OPT = s
-- note only in the optional table, which has no row for deals 2 and 4:
-- DEALS enumerates, OPT is joined on the left and the deals without a row stay.
Deal:require_storage{from = {w.DEALS, w.OPT}}
local o = n.Deal:with_namespace(O)
o.id = Deal.id
o.note = Deal.note
return o
