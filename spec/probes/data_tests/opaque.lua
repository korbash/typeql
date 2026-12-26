-- A fixed tuple has a document codec. The second component must be a
-- string even when the raw pair is present and unique. Integer | Unit
-- still has no unambiguous codec and must report no_evidence.
local n = tq.namespace("n")
local w = tq.namespace("w")
tq.use(n)
n.Item = tq.dimension{key = tq.Integer}
local Item = n.Item:with_namespace(n)
Item.identifier = Item.id.key[1]
Item:declare("pair", tq.product(tq.Integer, tq.String), {inverse = true})
Item:declare("level", tq.Integer | tq.Unit)
local t = n.Item:materialized_as{database = "fixture", table = "DT_OPAQUE"}
t.ID = Item.id.key[1]
t.PAIR = Item.pair
t.LEVEL = Item.level
w.ITEMS = t
Item:require_storage{from = {w.ITEMS}}
n.Note = tq.dimension{key = tq.Integer}
local Note = n.Note:with_namespace(n)
Note.identifier = Note.id.key[1]
local notes = tq.catalog{schema = n.Note, rows = {{ID = 1}}}
notes.ID = Note.id.key[1]
w.NOTES = notes
return n.Note
