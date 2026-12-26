local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local m = tq.use("rr_support").build(s, dwh)
local Sale, e, Ref, r, ref = m.Sale, m.e, m.Ref, m.r, m.ref
local O = tq.file_namespace("output")
local out = Sale:with_namespace(O)
out.identifier = e.id.key[1]
out.x = Sale:case{{e.rk:is_not(), ref.v}, default = 0}:is_not()
out.y = Sale:case{{ref.v:gt(150), ref.v}}:is_not()
out.z = ref.w:eq(true):coalesce(false)
return out
