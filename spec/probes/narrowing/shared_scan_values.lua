-- Two parts of one base stored in one table, read by one scan. A value
-- computed over a part's column (a default, a presence test, a choice) is
-- computed on that part's rows only: the type the part gives the column
-- says nothing about the rows of the other part.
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
out.refund_or = op.refund:coalesce(-1)
out.missing = op.refund:is()
out.label = s.Op:case{{op.refund:is(), "none"}, {op.refund:gt(15), "big"}, default = "small"}
return out
