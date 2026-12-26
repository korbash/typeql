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
-- A local union reads the fields of its local branches. A field of one
-- branch is null on the other, and branch types join: `mixed` is an
-- Integer on the detail level and a String on the total.
by_status.only_detail = Deal.amount:sum{by = detail}
by_status.mixed = Deal.amount:max{by = detail}
total.mixed = "total"
local levels = tq.one_of{by_status, total}
levels.double = levels.n * 2
return levels
