-- A declared subset whose property is required, stored in a table that also
-- holds rows without it. The table inverse tests the column before the
-- subset's promise about that property applies.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.Q = tq.dimension{key = tq.Integer}
s.Closed = tq.dimension(s.Q)
local closed = s.Closed:with_namespace(s)
closed:declare("closed", tq.Integer)
local t = s.Closed:materialized_as{database = "fixture", table = "NR_CLOSED", key = {"ID"}}
local row = t:row{CLOSED = tq.Integer}
t.ID = closed.id.key[1]
t.CLOSED = closed.closed
t:with_inverse(function(rows) return rows:filter(rows.CLOSED:is_not()) end)
dwh.NR_CLOSED = t
closed:require_storage{from = {dwh.NR_CLOSED}}
local out = s.Closed:with_namespace(O)
out.identifier = closed.id.key[1]
out.closed = closed.closed
return out
