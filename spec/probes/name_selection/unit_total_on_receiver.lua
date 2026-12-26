local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
s.Deal = tq.dimension{key = tq.Integer}
local Deal = s.Deal
Deal:declare("status", tq.String)
Deal:declare("amount", tq.Integer)
local t = tq.catalog{schema = Deal, rows = {
  {ID = 1, STATUS = "paid", AMOUNT = 10}, {ID = 2, STATUS = "paid", AMOUNT = 30}, {ID = 3, STATUS = "all", AMOUNT = 60}}}
t.ID = Deal.id.key[1]
t.STATUS = Deal.status
t.AMOUNT = Deal.amount
dwh.DEALS = t
-- An aggregate without `by` is defined on Unit. In a formula over another
-- receiver it means its value at tq.unit: one constant on every fact,
-- computed once.
local O = tq.file_namespace("output")
local out = Deal:with_namespace(O)
out.amount = Deal.amount
out.deals = Deal:count()
out.share = Deal.amount / Deal.amount:sum{}
out.above_average = Deal.amount:gt(Deal.amount:avg{})
out.mean_of_paid = Deal:filter(Deal.status:eq("paid")).amount:sum{} / Deal:filter(Deal.status:eq("paid")):count()
return out
