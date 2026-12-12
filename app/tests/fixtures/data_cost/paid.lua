local shop = tq.use("shop")
local report = shop.Paid:with_namespace(tq.file_namespace("output"))
report.id = shop.Deal.id
report.country = shop.Deal.buyer.country
return report
