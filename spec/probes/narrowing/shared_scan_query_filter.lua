-- A query filter that keeps rows of both parts of a partition stored in one
-- table: its default for a missing value is decided on the physical row,
-- not by the type either part gives the column.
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
O.Rows = s.Op:filter(op.refund:coalesce(0):lt(20))
local out = O.Rows:with_namespace(O)
out.identifier = op.id.key[1]
out.refund = op.refund
out.refund_or = op.refund:coalesce(0)
return out
