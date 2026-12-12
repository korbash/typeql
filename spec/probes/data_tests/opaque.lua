-- A tuple column and a column of T | Unit are read as stored: their presence
-- and equality are tested (not_null, unique), their membership in the type is
-- not, and the list says so (value_type with outcome no_evidence).
local n = tq.namespace("n")
local w = tq.namespace("w")
tq.use(n)
n.Item = tq.dimension()
local Item = n.Item:with_namespace(n)
Item:declare("id", tq.Integer, {inverse = true})
Item:declare("pair", tq.product(tq.Integer, tq.String), {inverse = true})
Item:declare("level", tq.Integer | tq.Unit)
local t = n.Item:materialized_as{database = "fixture", table = "DT_OPAQUE"}
t.ID = Item.id
t.PAIR = Item.pair
t.LEVEL = Item.level
w.ITEMS = t
Item:require_storage{from = {w.ITEMS}}
n.Note = tq.dimension()
local Note = n.Note:with_namespace(n)
Note:declare("id", tq.Integer, {inverse = true})
local notes = tq.catalog{schema = n.Note, rows = {{ID = 1}}}
notes.ID = Note.id
w.NOTES = notes
return n.Note
