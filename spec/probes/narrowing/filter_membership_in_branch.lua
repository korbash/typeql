-- On its own fact `x:is(R:filter(p))` is `p` (§3.2, rule 9): in the branch
-- the filter's condition holds and the refund is present.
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
s.Refund = s.Op:filter(op.refund:is_not())
local out = s.Op:with_namespace(O)
out.identifier = op.id.key[1]
out.refund = s.Op:case{{s.Op:is(s.Refund), op.refund}, default = 0}
return out
