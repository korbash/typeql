-- A filter on the image key beside a reader of the same aggregate at
-- `day - 1`: the arithmetic of the key is not inverted, so that reader needs
-- every group and the stage stays whole (rows as without the filter).
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
local Sale, e = base("Sale", tq.Integer, {day = tq.Integer, amount = tq.Integer | nil}, {
  {ID = 1, DAY = 1, AMOUNT = 5}, {ID = 2, DAY = 1, AMOUNT = 7},
  {ID = 3, DAY = 2, AMOUNT = 11}, {ID = 4, DAY = 2},
  {ID = 5, DAY = 2, AMOUNT = 13}, {ID = 6, DAY = 3, AMOUNT = 17}})
local days = e.day:image{"day"}
days.total = e.amount:sum{by = e.day}
days.sales = Sale:count{by = e.day}
s.Days = days
local d = s.Days:with_namespace(s)
local total = e.amount:sum{by = e.day}
d.previous_total = total:at(d.day - 1)
O.Rows = s.Days:filter(d.day:eq(2))
local out = O.Rows:with_namespace(O)
out.day = d.day
out.total = d.total
out.sales = d.sales
out.previous_total = d.previous_total
return out
