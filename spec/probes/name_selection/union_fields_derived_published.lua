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
local total = tq.tuple{level = "", axis = tq.unit}:image()
total.n = Deal:count()
-- An own field computed from a field of the levels is published with them
-- in the namespace this file imports.
local levels = tq.one_of{by_status, total}
levels.double = levels.n * 2
levels.next = levels.double + 1
s.Levels = levels
return s.Levels
