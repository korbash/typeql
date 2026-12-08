-- Typed days: a range of days on the image key.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
local Sale, e = base("Sale", tq.Integer, {day = tq.Day, amount = tq.Integer}, {
  {ID = 1, DAY = tq.value(tq.Day, "2026-11-20"), AMOUNT = 5},
  {ID = 2, DAY = tq.value(tq.Day, "2026-11-21"), AMOUNT = 7},
  {ID = 3, DAY = tq.value(tq.Day, "2026-11-22"), AMOUNT = 11},
  {ID = 4, DAY = tq.value(tq.Day, "2026-11-22"), AMOUNT = 13},
  {ID = 5, DAY = tq.value(tq.Day, "2026-11-23"), AMOUNT = 17}})
local days = e.day:image{"day"}
days.total = e.amount:sum{by = e.day}
s.Days = days
local d = s.Days:with_namespace(s)
O.Rows = s.Days:filter(d.day:gte(d.day:literal("2026-11-21", tq.Day)):and_(d.day:lte(d.day:literal("2026-11-22", tq.Day))))
local out = O.Rows:with_namespace(O)
out.day = d.day
out.total = d.total
return out
