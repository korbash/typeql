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
-- A tuple of totals is a total. Its roles are read on every deal.
local totals = tq.tuple{deals = Deal:count(), sum = Deal.amount:sum()}
local pair = tq.tuple(Deal:count(), Deal.amount:sum())
out.code = Deal.id.key[1]
out.deals = totals.deals
out.sum = pair[2]
out.mean = pair[2] / pair[1]
out.value = Deal:case{{Deal.amount:gt(15), totals}}.sum
out.guarded = Deal:case{{Deal.amount:sum():is_not(), Deal:count()}, default = 0}
return out
