-- A true comparison never has a NULL operand (§3.2, rule 3): on the facts a
-- filter by an ordering keeps, the compared field is present.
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
O.Rows = s.Op:filter(op.refund:gt(15))
local out = O.Rows:with_namespace(O)
out.identifier = op.id.key[1]
out.refund = op.refund
return out
