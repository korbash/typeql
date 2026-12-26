-- The image of a column that two parts of one base store in one table, and
-- a lookup into it from the rows of both parts: a row of the part without
-- the value finds no group, a row of the other part finds its own.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.Op = tq.dimension{key = tq.Integer}
local op = s.Op:with_namespace(s)
op:declare("refund", tq.Integer | nil)
s.Refund = s.Op:filter(op.refund:is_not())
s.Plain = s.Op:filter(op.refund:is())
local refunds = s.Refund:materialized_as{database = "fixture", table = "NR_OPS", key = {"ID"}}
refunds.ID = op.id.key[1]
refunds.REFUND = op.refund
dwh.NR_REFUNDS = refunds
local plain = s.Plain:materialized_as{database = "fixture", table = "NR_OPS", key = {"ID"}}
plain.ID = op.id.key[1]
plain.REFUND = op.refund
dwh.NR_PLAIN = plain
op:require_storage{from = {dwh.NR_REFUNDS, dwh.NR_PLAIN}}
local out = s.Op:with_namespace(O)
out.identifier = op.id.key[1]
out.same = s.Op:count{by = op.refund}:at(op.refund)
out.value = op.refund:image{"value"}.value:at(op.refund)
return out
