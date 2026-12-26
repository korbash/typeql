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
-- A condition built only from totals holds on all deals or on none.
out.code = Deal.id.key[1]
out.all = Deal:filter(Deal:count():gt(2)):count()
out.none = Deal:filter(Deal:count():gt(5)):count()
out.explicit = Deal:filter(Deal:count():at(tq.unit):gt(2)):count()
out.partly = Deal:filter(Deal:count():gt(2):and_(Deal.amount:gt(15))).amount:sum()
out.nested = Deal:filter(Deal.amount:gt(15)):filter(Deal.amount:sum():is_not()):count()
return out
