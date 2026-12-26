-- A subset selected by presence of a value of several physical kinds stored
-- in one column of a table that also holds rows without it.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.Q = tq.dimension{key = tq.Integer}
local q = s.Q:with_namespace(s)
q:declare("v", tq.Integer | tq.String | nil)
s.Valued = s.Q:filter(q.v:is_not())
local valued = s.Valued:with_namespace(s)
local t = s.Valued:materialized_as{database = "fixture", table = "NR_MIXED", key = {"ID"}}
t.ID = q.id.key[1]
t.V = q.v
dwh.NR_MIXED = t
valued:require_storage{from = {dwh.NR_MIXED}}
local out = s.Valued:with_namespace(O)
out.identifier = q.id.key[1]
out.kind = s.Valued:case{{valued.v:is(tq.Integer), "integer"}, default = "text"}
return out
