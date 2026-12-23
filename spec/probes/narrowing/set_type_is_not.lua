-- A filter that excludes a branch of a union by `is_not` narrows the set's
-- type (§3.2): a metric of the other branch applies without Null.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.A = tq.dimension{key = tq.Integer}
s.B = tq.dimension{key = tq.Integer}
local a = s.A:with_namespace(s)
local b = s.B:with_namespace(s)
local ta = s.A:materialized_as{database = "fixture", table = "NR_CLOSED", key = {"ID"}}
ta.ID = a.id.key[1]
ta.CLOSED = tq.unused
dwh.NR_A = ta
local tb = s.B:materialized_as{database = "fixture", table = "NR_TOPUPS", key = {"ID"}}
tb.ID = b.id.key[1]
dwh.NR_B = tb
a:require_storage{from = {dwh.NR_A}}
b:require_storage{from = {dwh.NR_B}}
b.double = b.id.key[1] * 2
local U = s.A | s.B
O.OnlyB = U:filter(U:is_not(s.A))
local out = O.OnlyB:with_namespace(O)
out.double = b.double
return out
