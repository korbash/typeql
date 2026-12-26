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
local Paid = Deal:filter(Deal.status:eq("paid"))
local O = tq.file_namespace("output")
local out = Deal:with_namespace(O)
out.code = Deal.id.key[1]
-- A share of two totals. Each total aggregates its own source, their values
-- meet at tq.unit.
out.share = Paid:count() / Deal:count()
out.explicit = Paid:count():at(tq.unit) / Deal:count():at(tq.unit)
out.of_unpaid = Deal.amount / (Deal.amount:sum() - Paid.amount:sum())
out.filled = Deal:filter(Deal.amount:gt(1000)).amount:sum():coalesce(Paid.amount:sum())
return out
