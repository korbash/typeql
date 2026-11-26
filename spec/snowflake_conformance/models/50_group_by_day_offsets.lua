local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = require("support")(s, dwh)
local O = tq.file_namespace("output")
local A, a = base("A", tq.Integer, {ts = tq.String, amt = tq.Integer}, {
  {ID = 1, TS = "2024-03-31T23:30:00-02:00", AMT = 1},
  {ID = 2, TS = "2024-04-01T00:30:00+03:00", AMT = 2},
  {ID = 3, TS = "2024-04-01T12:00:00Z", AMT = 4},
  {ID = 4, TS = "2024-03-31T00:00:00Z", AMT = 8},
})
local day = a.ts:to_datetime():to_day()
local img = day:image{"day"}
img.n = A:count{by = day}
img.amt = a.amt:sum{by = day}
img.month = img.day:to_month()
return img
