local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = require("support")(s, dwh)
local O = tq.file_namespace("output")
local A, a = base("A", tq.Integer, {ts = tq.String, b = tq.Bool}, {
  {ID = 1, TS = "2024-03-31T23:30:00Z", B = true},
  {ID = 2, TS = "2024-04-01T00:30:00+03:00", B = false},
  {ID = 3, TS = "2024-12-31T23:59:59.999Z", B = false},
})
local t = a.ts:to_datetime()
local out = A:with_namespace(O)
out.id = a.id
out.t = t
out.day = t:to_day()
out.month = t:to_month()
out.year = t:to_year()
out.hour = t:to_hour()
out.notb = a.b:eq(false)
out.after = t:gt(tq.value(tq.Time, "2024-03-31T22:00:00Z"))
return out
