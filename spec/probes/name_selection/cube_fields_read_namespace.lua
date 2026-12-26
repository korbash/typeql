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
-- The union takes the fields of its levels: `n`, `level` and `axis` are
-- one function each, declared on the union and published with it in the
-- namespace this file imports. That publication is no candidate of the
-- read it is computed from.
s.Levels = tq.one_of{by_status, total}
local O = tq.file_namespace("output")
local out = s.Levels:with_namespace(O)
out.level = s.Levels.level
out.n = s.Levels.n
out.double = s.Levels.n * 2
return out
