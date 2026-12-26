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
local O = tq.file_namespace("output")
local out = Deal:with_namespace(O)
-- `f:at(tq.unit)` is the value the rule infers, also for a composite total.
out.code = Deal.id.key[1]
out.sum = (Deal:count() + Deal.amount:sum()):at(tq.unit)
out.test = Deal.amount:sum():is_not():at(tq.unit)
out.role = tq.tuple{deals = Deal:count(), sum = Deal.amount:sum()}:at(tq.unit).deals
out.status = Deal:first{order_by = Deal.amount}.status:at(tq.unit)
return out
