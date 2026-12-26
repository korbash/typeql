local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local m = tq.use("rr_support").build(s, dwh)
local Sale, e, Ref, r, ref = m.Sale, m.e, m.Ref, m.r, m.ref
local O = tq.file_namespace("output")
local out = Sale:with_namespace(O)
out.identifier = e.id.key[1]
out.f = e.f
out.nf = e.f:not_()
out.ft = e.f:eq(true)
out.ff = e.f:ne(true)
out.c = e.f:choose(1, 0)
out.isn = e.f:is()
return out
