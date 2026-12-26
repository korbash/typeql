local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local m = tq.use("rr_support").build(s, dwh)
local Sale, e, Ref, r, ref = m.Sale, m.e, m.Ref, m.r, m.ref
local O = tq.file_namespace("output")
local out = Sale:with_namespace(O)
out.identifier = e.id.key[1]
out.x = e.f:and_(e.a:gt(5))
out.y = e.f:or_(e.a:gt(5))
out.z = e.f:and_(ref.w)
return out
