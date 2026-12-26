-- A condition on a case result in a case branch keeps only compatible arms
-- of that case, as it does in a filter (§3.2, rule 6): `state > 0` means
-- the refund is present.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.Op = tq.dimension{key = tq.Integer}
local op = s.Op:with_namespace(s)
op:declare("refund", tq.Integer | nil)
local t = s.Op:materialized_as{database = "fixture", table = "NR_OPS", key = {"ID"}}
t.ID = op.id.key[1]
t.REFUND = op.refund
dwh.NR_OPS = t
op:require_storage{from = {dwh.NR_OPS}}
op.state = s.Op:case{{op.refund:is(), -1}, default = 1}
local out = s.Op:with_namespace(O)
out.identifier = op.id.key[1]
out.refund = s.Op:case{{op.state:gt(0), op.refund}, default = 0}
return out
