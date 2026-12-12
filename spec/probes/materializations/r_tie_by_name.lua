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
local a = n.Deal:materialized_as{database = "fixture", table = "MZ_DEALS"}
a.ID = Deal.id
a.AMOUNT = Deal.amount
w.A_DEALS = a
local b = n.Deal:materialized_as{database = "fixture", table = "MZ_DEALS_X"}
b.ID = Deal.id
b.NOTE = Deal.note
w.B_NOTES = b
local c = n.Deal:materialized_as{database = "fixture", table = "MZ_DEALS_WIDE"}
c.ID = Deal.id
c.NOTE = Deal.note
w.C_NOTES = c
-- B_NOTES and C_NOTES each cover the query alone: the tie goes to the
-- first by name, B_NOTES.
Deal:require_storage{from = {w.A_DEALS, w.B_NOTES, w.C_NOTES}}
local o = n.Deal:with_namespace(O)
o.id = Deal.id
o.note = Deal.note
return o
