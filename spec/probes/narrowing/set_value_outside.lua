-- A set read as a value: the fact where it belongs to the set, SQL NULL
-- elsewhere. On the set itself the value is never missing.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.Q = tq.dimension{key = tq.Integer}
local q = s.Q:with_namespace(s)
q:declare("closed", tq.Integer | nil)
local t = s.Q:materialized_as{database = "fixture", table = "NR_CLOSED", key = {"ID"}}
t.ID = q.id.key[1]
t.CLOSED = q.closed
dwh.NR_QS = t
q:require_storage{from = {dwh.NR_QS}}
s.Closed = s.Q:filter(q.closed:is_not())
local out = s.Q:with_namespace(O)
out.identifier = q.id.key[1]
out.closed_fact = s.Closed
out.self = s.Q
return out
