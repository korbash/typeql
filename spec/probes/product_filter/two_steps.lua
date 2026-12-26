local ns = tq.namespace("product_filter_model")
tq.use(ns)
local probes = tq.use("product_filter_probes")
local Buy, Sale = probes.build(ns, tq.file_namespace("storage"))
local combinations = tq.product{buy = Buy, sale = Sale}
local buy, sale = combinations.buy, combinations.sale
local candidates = combinations:filter(buy.source:eq(sale.source)
  :and_(buy.instance:eq(sale.instance))
  :and_(buy.at:lt(sale.at)))
Sale:with_namespace(ns).latest = candidates.buy.at:max{by = candidates.sale}
local latest = combinations:filter(buy.source:eq(sale.source)
  :and_(buy.instance:eq(sale.instance))
  :and_(buy.at:eq(sale.latest)))
local out = Buy:with_namespace(tq.file_namespace("output"))
out.identifier = Buy.id.key[1]
out.first = latest.sale.at:min{by = latest.buy}
return out
