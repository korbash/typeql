local ns = tq.namespace("product_filter_model")
tq.use(ns)
local probes = tq.use("product_filter_probes")
local Buy, Sale = probes.build(ns, tq.file_namespace("storage"))
local combinations = tq.product{buy = Buy, sale = Sale}
local buy, sale = combinations.buy, combinations.sale
local candidates = combinations:filter(buy.source:eq(sale.source)
  :and_(buy.item.lot.instance:eq(sale.item.lot.instance))
  :and_(buy.at:lt(sale.at)))
local out = Sale:with_namespace(tq.file_namespace("output"))
out.identifier = Sale.id.key[1]
out.latest = candidates.buy.at:max{by = candidates.sale}
return out
