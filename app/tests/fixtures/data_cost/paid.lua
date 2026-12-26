local shop = tq.use("shop")
local report = shop.Paid:with_namespace(tq.file_namespace("output"))
report.identifier = shop.Deal.id.key[1]
report.country = shop.Deal.buyer.country
return report
