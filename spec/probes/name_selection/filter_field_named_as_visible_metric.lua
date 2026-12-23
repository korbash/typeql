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
-- `status` is already visible on Deal, and the filter is a part of Deal.
-- A local field of the filter under that name is a second function on an
-- overlapping domain. Nothing replaces or outranks the visible metric:
-- showing the filter is ambiguous.
local Big = Deal:filter(Deal.amount:gt(15))
Big.status = Big.amount
return Big
