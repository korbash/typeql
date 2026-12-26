local ns = tq.namespace("product_filter_model")
tq.use(ns)
local probes = tq.use("product_filter_probes")
local Buy, Sale = probes.build(ns, tq.file_namespace("storage"))
local triples = tq.product{a = Buy, b = Sale, c = Buy}
local candidates = triples:filter(triples.a.instance:eq(triples.b.instance)
  :and_(triples.b.instance:eq(triples.c.instance)))
local out = Sale:with_namespace(tq.file_namespace("output"))
out.identifier = Sale.id.key[1]
out.n = candidates:count{by = candidates.b}
return out
