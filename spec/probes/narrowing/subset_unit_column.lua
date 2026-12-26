-- A subset selected by presence of a value that may be Unit, stored in one
-- column of a table that also holds rows without it. The column has no
-- scalar carrier, so the row condition reads the stored document itself.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.Q = tq.dimension{key = tq.Integer}
local q = s.Q:with_namespace(s)
q:declare("level", tq.Integer | tq.Unit | nil)
s.Leveled = s.Q:filter(q.level:is_not())
local leveled = s.Leveled:with_namespace(s)
local t = s.Leveled:materialized_as{database = "fixture", table = "NR_LEVELS", key = {"ID"}}
t.ID = q.id.key[1]
t.LEVEL = q.level
dwh.NR_LEVELS = t
local out = s.Leveled:with_namespace(O)
out.identifier = q.id.key[1]
out.numbered = leveled.level:is(tq.Integer)
return out
