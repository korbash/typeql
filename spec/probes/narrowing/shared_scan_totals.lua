-- Totals over a base read through two parts stored in one table: every row
-- is counted once, with the default of a missing value taken on the rows
-- of the part that lacks it.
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
local out = tq.Unit:with_namespace(O)
out.total = op.refund:coalesce(1):sum()
out.present = op.refund:count()
out.plain = s.Plain:count()
return out
