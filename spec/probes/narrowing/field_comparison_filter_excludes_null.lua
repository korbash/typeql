-- A true comparison of two fields has two present operands (§3.2, rule 3).
-- The same field of another fact, read through a reference, may be missing.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local O = tq.file_namespace("output")
s.Span = tq.dimension{key = tq.Integer}
local span = s.Span:with_namespace(s)
span:declare("a", tq.Integer | nil)
span:declare("b", tq.Integer | nil)
span:declare("other", s.Span)
local t = s.Span:materialized_as{database = "fixture", table = "NR_SPANS", key = {"ID"}}
t.ID = span.id.key[1]
t.A = span.a
t.B = span.b
t.OTHER = span.other.id.key[1]
dwh.NR_SPANS = t
span:require_storage{from = {dwh.NR_SPANS}}
O.Rows = s.Span:filter(span.a:lt(span.b))
local out = O.Rows:with_namespace(O)
out.identifier = span.id.key[1]
out.a = span.a
out.b = span.b
out.other_a = span.other.a
return out
