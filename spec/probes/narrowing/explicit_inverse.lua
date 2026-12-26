-- A subset selected by presence of a field and stored in a table that also
-- holds rows outside the subset. The row condition comes from the subset's
-- filter; the column's own type on the subset must not decide it.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.Q = tq.dimension{key = tq.Integer}
local q = s.Q:with_namespace(s)
q:declare("closed", tq.Integer | nil)
s.Closed = s.Q:filter(q.closed:is_not())
local closed = s.Closed:with_namespace(s)
local t = s.Closed:materialized_as{database = "fixture", table = "NR_CLOSED", key = {"ID"}}
t.ID = q.id.key[1]
t.CLOSED = q.closed
t:with_inverse(function(rows) return rows:filter(rows.CLOSED:is_not()) end)
dwh.NR_CLOSED = t
closed:require_storage{from = {dwh.NR_CLOSED}}
local out = s.Closed:with_namespace(O)
out.identifier = q.id.key[1]
out.closed = closed.closed
return out
