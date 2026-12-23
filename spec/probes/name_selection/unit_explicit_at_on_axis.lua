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
-- A cube with one axis and no level tuple: a row is a status or tq.unit.
-- The measure `n` is defined on String | Unit. Its domain contains Unit
-- but is not Unit, so nothing is inferred: the total row is read
-- explicitly with `:at(tq.unit)`.
local by_status = Deal.status:image()
by_status.n = Deal:count{by = Deal.status}
local total = tq.unit:image()
total.n = Deal:count()
local levels = tq.one_of{by_status, total}
local O = tq.file_namespace("output")
local out = Deal:with_namespace(O)
out.amount = Deal.amount
out.own_status = levels.n:at(Deal.status)
out.all = levels.n:at(tq.unit)
return out
