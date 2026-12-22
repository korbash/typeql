-- A subset selected by presence of a tuple stored in one column of a table
-- that also holds rows without it. The tuple has no scalar carrier; the row
-- condition still reads the stored value, not the subset's promise.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.Q = tq.dimension{key = tq.Integer}
local q = s.Q:with_namespace(s)
q:declare("pair", tq.product(tq.Integer, tq.String) | nil)
s.Paired = s.Q:filter(q.pair:is_not())
local paired = s.Paired:with_namespace(s)
local t = s.Paired:materialized_as{database = "fixture", table = "NR_PAIRS", key = {"ID"}}
t.ID = q.id.key[1]
t.PAIR = q.pair
dwh.NR_PAIRS = t
paired:require_storage{from = {dwh.NR_PAIRS}}
local out = s.Paired:with_namespace(O)
out.identifier = q.id.key[1]
out.first = paired.pair[1]
out.second = paired.pair[2]
return out
