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
local out = D:with_namespace(O)
out.id = d.id
out.dy = d.day:to_year():to_number()
out.ty = d.at:to_year():to_number()
out.next = d.day:to_year():to_number() + 1
out.diff = d.at:to_year():to_number() - d.day:to_year():to_number()
out.half = d.day:to_year():to_number() / 2
return out
