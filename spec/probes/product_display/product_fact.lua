local probes = tq.use("product_display_probes")
local fields = tq.namespace("product_display_model")
tq.use(fields)
local P = probes.product(fields, false)
local out = P:with_namespace(tq.file_namespace("output"))
out.fact = P.triple
out.explicit = P[2].identifier
out.reference = P[2]
return out
