local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = require("support")(s, dwh)
local O = tq.file_namespace("output")
local D, d = base("D", tq.Integer, {day = tq.Day | nil, at = tq.Time | nil}, {
  {ID = 1, DAY = tq.value(tq.Day, "2026-03-15"), AT = tq.value(tq.Time, "2025-12-31T23:59:59Z")},
  {ID = 2, DAY = tq.value(tq.Day, "2025-12-31"), AT = tq.value(tq.Time, "2026-07-01T10:00:00Z")},
  {ID = 3}})
O.F = D:filter(d.at:to_year():to_number():eq(2026))
local out = O.F:with_namespace(O)
out.id = d.id
out.y = d.at:to_year():to_number()
return out
