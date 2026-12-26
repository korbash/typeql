-- `p:not_()` keeps the facts where the comparison is FALSE: both operands
-- are present there too (§3.2, rules 3 and 4).
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.Span = tq.dimension{key = tq.Integer}
local span = s.Span:with_namespace(s)
span:declare("a", tq.Integer | nil)
span:declare("b", tq.Integer | nil)
local t = s.Span:materialized_as{database = "fixture", table = "NR_SPANS", key = {"ID"}}
t.ID = span.id.key[1]
t.A = span.a
t.B = span.b
dwh.NR_SPANS = t
span:require_storage{from = {dwh.NR_SPANS}}
O.Rows = s.Span:filter(span.a:lt(span.b):not_())
local out = O.Rows:with_namespace(O)
out.identifier = span.id.key[1]
out.a = span.a
out.b = span.b
return out
