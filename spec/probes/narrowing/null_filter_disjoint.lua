-- A true comparison excludes NULL (§3.2, rule 3): `x:is()` is disjoint from
-- every filter by a comparison of `x`, and `p:is()` from the filter by `p`.
-- Each pair publishes one name, which registration accepts only when the
-- domains are proved disjoint (§7.2).
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.Op = tq.dimension{key = tq.Integer}
local Op = s.Op
local op = s.Op:with_namespace(s)
op:declare("refund", tq.Integer | nil)
local t = s.Op:materialized_as{database = "fixture", table = "NR_OPS", key = {"ID"}}
t.ID = op.id.key[1]
t.REFUND = op.refund
dwh.NR_OPS = t
op:require_storage{from = {dwh.NR_OPS}}
op.big = op.refund:gt(15)
s.Absent = Op:filter(op.refund:is())
s.Positive = Op:filter(op.refund:gt(0))
s.Below = Op:filter(op.refund:lt(op.id.key[1] * 20))
s.Unknown = Op:filter(op.big:is())
s.Big = Op:filter(op.big)
s.Absent.by_literal = "absent"
s.Positive.by_literal = "positive"
s.Absent.by_field = "absent"
s.Below.by_field = "below"
s.Unknown.by_self = "unknown"
s.Big.by_self = "big"
local out = Op:with_namespace(O)
out.identifier = op.id.key[1]
out.literal = op.by_literal
out.field = op.by_field
out.self = op.by_self
return out
