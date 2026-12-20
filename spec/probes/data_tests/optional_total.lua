-- An optional table (a fact may lack its row; a present row is checked as
-- in any table, t:row typed without the added nil) and a table of the one
-- fact of Unit: it has exactly one row.
local n = tq.namespace("n")
local w = tq.namespace("w")
tq.use(n)
n.Deal = tq.dimension{key = tq.Integer}
local Deal = n.Deal:with_namespace(n)
Deal.identifier = Deal.id.key[1]
Deal:declare("amount", tq.Number)
Deal:declare("bonus", tq.Number)
local d = n.Deal:materialized_as{database = "fixture", table = "DT_DEALS"}
d.ID = Deal.id.key[1]
d.AMOUNT = Deal.amount
w.DEALS = d
local o = n.Deal:materialized_as{database = "fixture", table = "DT_BONUS", optional = true}
local row = o:row{B = tq.Number}
o.ID = Deal.id.key[1]
o[row.B:coalesce(0)] = Deal.bonus
w.BONUS = o
Deal:require_storage{from = {w.DEALS, w.BONUS}}
local total = tq.Unit:materialized_as{database = "fixture", table = "DT_TOTAL"}
total.DEALS = n.Deal:count()
w.TOTAL = total
n.Note = tq.dimension{key = tq.Integer}
local Note = n.Note:with_namespace(n)
Note.identifier = Note.id.key[1]
local notes = tq.catalog{schema = n.Note, rows = {{ID = 1}}}
notes.ID = Note.id.key[1]
w.NOTES = notes
return n.Note
