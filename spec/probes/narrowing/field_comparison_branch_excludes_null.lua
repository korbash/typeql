-- A branch on a comparison of two fields reads both as present. The default
-- also takes facts where the comparison is NULL, so it may be missing.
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
local out = s.Span:with_namespace(O)
out.identifier = span.id.key[1]
out.larger = s.Span:case{{span.a:gte(span.b), span.a}, {span.a:lt(span.b), span.b}, default = 0}
out.rest = s.Span:case{{span.a:lt(span.b), span.b}, default = span.a}
return out
