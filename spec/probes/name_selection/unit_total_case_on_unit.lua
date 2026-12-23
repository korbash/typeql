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
-- A case written on tq.Unit is a total as well. The first condition is
-- unknown on the empty filter and does not match.
local none = Deal:filter(Deal.amount:gt(1000)).amount:sum()
local size = tq.Unit:case{{none:gt(2), "big"}, {Deal:count():gt(2), "middle"}, default = "small"}
out.code = Deal.id.key[1]
out.size = size
out.label = Deal.status .. size
out.known = size:is_not()
out.fixed = tq.Unit:case{{true, 5}} + Deal.amount
return out
