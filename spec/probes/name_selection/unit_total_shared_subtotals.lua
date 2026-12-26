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
-- Every step reads the previous total twice. The value at tq.unit is built
-- once for each step, not once for each path to it.
local total = Deal:count()
for _ = 1, 40 do total = total + total end
out.code = Deal.id.key[1]
out.above = Deal.amount + total
return out
