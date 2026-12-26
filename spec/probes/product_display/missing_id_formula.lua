local probes = tq.use("product_display_probes")
local fields = tq.namespace("product_display_model")
tq.use(fields)
local P = probes.product(fields, true)
local out = P:with_namespace(tq.file_namespace("output"))
out.member = P.triple:is(P)
out.third = P[3].identifier
return out
