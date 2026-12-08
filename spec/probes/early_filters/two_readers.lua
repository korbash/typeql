-- Two readers with different known days share one stage over both days;
-- a reader without a known day keeps the stage whole.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
local Sale, e = base("Sale", tq.Integer, {day = tq.Integer | nil, user = tq.Integer, amount = tq.Integer | nil}, {
  {ID = 1, DAY = 1, USER = 1, AMOUNT = 5}, {ID = 2, DAY = 1, USER = 2, AMOUNT = 7},
  {ID = 3, DAY = 2, USER = 1, AMOUNT = 11}, {ID = 4, DAY = 2, USER = 1},
  {ID = 5, DAY = 2, USER = 2, AMOUNT = 13}, {ID = 6, DAY = 3, USER = 1, AMOUNT = 17},
  {ID = 7, DAY = 4, USER = 2, AMOUNT = 19}, {ID = 8, USER = 1, AMOUNT = 23}})
local days = e.day:image{"day"}
days.total = e.amount:sum{by = e.day}
days.sales = Sale:count{by = e.day}
s.Days = days
local d = s.Days:with_namespace(s)
local total = e.amount:sum{by = e.day}
d.third = total:at(d.day:literal(3, tq.Integer))
d.before = total:at(d.day - 1)
O.Rows = s.Days:filter(d.day:eq(2))
local out = O.Rows:with_namespace(O)
out.day = d.day
out.total = d.total
out.third = d.third
return out
