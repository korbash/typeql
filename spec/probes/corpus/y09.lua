local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = require("support")(s, dwh)
local O = tq.file_namespace("output")
local D, d = base("D", tq.Integer, {day = tq.Day | nil, at = tq.Time | nil}, {
  {ID = 1, DAY = tq.value(tq.Day, "2026-01-01"), AT = tq.value(tq.Time, "2025-12-31T23:59:59Z")},
  {ID = 2, DAY = tq.value(tq.Day, "2025-12-31"), AT = tq.value(tq.Time, "2026-01-01T00:00:00Z")},
  {ID = 3, DAY = tq.value(tq.Day, "1999-06-15"), AT = tq.value(tq.Time, "2026-01-01T01:00:00+03:00")},
  {ID = 4},
  {ID = 5, DAY = tq.value(tq.Day, "0001-01-01"), AT = tq.value(tq.Time, "9999-12-31T23:59:59Z")}})
local out = tq.Unit:with_namespace(O)
out.mx = d.day:to_year():to_number():max()
out.mn = d.at:to_year():to_number():min()
out.sm = d.at:to_year():to_number():sum()
out.av = d.at:to_year():to_number():avg()
return out
