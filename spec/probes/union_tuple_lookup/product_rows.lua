local ns = tq.use("union_tuple_product")
local probes = tq.use("union_tuple_lookup_probes")
local P = probes.product(ns, function(d) return tq.tuple(d.key, d.key:eq(7)) end, true)
local out = P:with_namespace(tq.file_namespace("output"))
out.k = P[1].key:eq(1):choose(tq.tuple(P[1], P[2]:with_namespace(ns).identifier), tq.unit)
return out
