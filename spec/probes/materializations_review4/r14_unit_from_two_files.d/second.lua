local n = tq.namespace("n")
local w = tq.namespace("w")
tq.use(n)
tq.set_default_namespace(n)
local Deal = n.Deal:with_namespace(n)
tq.Unit.paid2 = n.Paid:with_namespace(n).amount:sum{}
local t = tq.Unit:materialized_as{database = "fixture", table = "R_TOTAL_P"}
t.PAID_TOTAL = t.paid2
w.TOTAL_P = t
tq.Unit:require_storage{from = {w.TOTAL_P}}
