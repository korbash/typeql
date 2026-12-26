local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local m = tq.use("rr_support").build(s, dwh)
local Sale, e, Ref, r, ref = m.Sale, m.e, m.Ref, m.r, m.ref
local O = tq.file_namespace("output")
O.Rows = Sale:filter(ref.w:not_())
local out = O.Rows:with_namespace(O)
out.identifier = e.id.key[1]
out.v = ref.v:coalesce(-1)
return out
