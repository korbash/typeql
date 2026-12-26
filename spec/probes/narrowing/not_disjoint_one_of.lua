-- `D:filter(p)` and `D:filter(p:not_())` are provably disjoint, so they
-- form a one_of. A fact where `p` is NULL belongs to neither branch.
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
local large = op.refund:gt(15)
O.Split = tq.one_of{s.Op:filter(large), s.Op:filter(large:not_())}
local out = O.Split:with_namespace(O)
out.identifier = op.id.key[1]
return out
