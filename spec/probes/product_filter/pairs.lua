local ns = tq.namespace("product_filter_model")
tq.use(ns)
local probes = tq.use("product_filter_probes")
local Buy, Sale = probes.build(ns, tq.file_namespace("storage"))
local combinations = tq.product{buy = Buy, sale = Sale}
local buy, sale = combinations.buy, combinations.sale
local candidates = combinations:filter(buy.source:eq(sale.source)
  :and_(buy.instance:eq(sale.instance))
  :and_(buy.at:lt(sale.at)))
candidates.buy_id = candidates.buy.id.key[1]
candidates.sale_id = candidates.sale.id.key[1]
return candidates
