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
local detail = tq.tuple{level = "status", axis = Deal.status}
local by_status = detail:image()
by_status.n = Deal:count{by = detail}
local grand = tq.tuple{level = "", axis = tq.unit}
local total = grand:image()
total.n = Deal:count()
-- The roles, `level` and the measure come from the levels: on the union
-- each name is one function, with no manual case. The fields are published
-- in a namespace this file does not import.
local cube = tq.namespace("cube")
s:with_fields_in(cube).Levels = tq.one_of{by_status, total}
return s.Levels:with_namespace(cube)
