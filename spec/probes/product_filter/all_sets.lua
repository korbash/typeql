local ns = tq.namespace("product_filter_model")
tq.use(ns)
local probes = tq.use("product_filter_probes")
local Buy, Sale = probes.build(ns, tq.file_namespace("storage"))
local combinations = tq.product{buy = Buy, sale = Sale}
local buy, sale = combinations.buy, combinations.sale
local candidates = combinations:filter(buy.instance:eq(10))
local out = Sale:with_namespace(tq.file_namespace("output"))
out.id = Sale.id
out.n = candidates:count{by = candidates.sale}
return out
