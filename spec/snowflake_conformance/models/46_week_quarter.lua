local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = require("support")(s, dwh)
local O = tq.file_namespace("output")
local A, a = base("A", tq.Integer, {ts = tq.String}, {
  {ID = 1, TS = "2024-03-31T12:00:00Z"},
  {ID = 2, TS = "2024-04-01T00:00:00Z"},
  {ID = 3, TS = "2024-12-31T23:59:59Z"},
  {ID = 4, TS = "2024-03-31T23:30:00-02:00"},
})
local t = a.ts:to_datetime()
local out = A:with_namespace(O)
out.id = a.id
out.week = t:to_week()
out.quarter = t:to_quarter()
out.minute = t:to_minute()
out.day = t:to_day()
out.dweek = t:to_day():to_week()
return out
