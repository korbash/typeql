-- A lookup into a subset stored in a table with rows outside the subset
-- must not find those rows: the subset's row condition applies to the join.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.Topup = tq.dimension{key = tq.Integer}
local topup = s.Topup:with_namespace(s)
topup:declare("amount", tq.Integer | nil)
topup:declare("note", tq.String | nil)
local all = s.Topup:materialized_as{database = "fixture", table = "NR_TOPUPS", key = {"ID"}}
all.ID = topup.id.key[1]
dwh.NR_TOPUPS = all
s.Priced = s.Topup:filter(topup.amount:is_not())
local priced = s.Priced:with_namespace(s)
local t = s.Priced:materialized_as{database = "fixture", table = "NR_PRICES", key = {"ID"}}
t.ID = topup.id.key[1]
t.AMOUNT = topup.amount
t.NOTE = topup.note
dwh.NR_PRICES = t
priced:require_storage{from = {dwh.NR_PRICES}}
local found = priced.id.key[1]:inverse(topup.id.key[1]):with_namespace(s)
local out = s.Topup:with_namespace(O)
out.identifier = topup.id.key[1]
out.priced = found.id.key[1]
out.note = found.note
return out
