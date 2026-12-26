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
-- The first fact without `by` is a total whose value is a deal. Its
-- properties and identity are read from that one deal.
local least = Deal:first{order_by = Deal.amount}
local Small = Deal:filter(Deal.amount:lt(15))
out.code = Deal.id.key[1]
out.least_status = least.status
out.least_id = least.id.key[1]
out.above = Deal.amount - least.amount
out.is_least = Deal.id:eq(least.id)
out.least_small = least:is(Small)
return out
