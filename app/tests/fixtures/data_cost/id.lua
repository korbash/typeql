local shop = tq.use("shop")
local report = shop.Paid:with_namespace(tq.file_namespace("output"))
report.id = shop.Deal.id
return report
