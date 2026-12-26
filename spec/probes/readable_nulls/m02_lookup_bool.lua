local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local m = tq.use("rr_support").build(s, dwh)
local Sale, e, Ref, r, ref = m.Sale, m.e, m.Ref, m.r, m.ref
local O = tq.file_namespace("output")
local out = Sale:with_namespace(O)
out.identifier = e.id.key[1]
out.x = ref.w:coalesce(false)
out.y = ref.w:not_():coalesce(true)
out.z = ref.w:is_not()
out.q = ref.v:is_not()
return out
