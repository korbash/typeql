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
-- A stored column holds a formula over the row's own fact, not a total.
local t2 = tq.catalog{schema = Deal, rows = {{ID = 1, TOTAL = 3}, {ID = 2, TOTAL = 3}, {ID = 3, TOTAL = 3}}}
t2.ID = Deal.id.key[1]
t2.TOTAL = Deal:count()
dwh.TOTALS = t2
return Deal
