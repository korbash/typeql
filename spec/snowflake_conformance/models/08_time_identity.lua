local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = require("support")(s, dwh)
local O = tq.file_namespace("output")
local A, a = base("A", tq.Integer, {ts = tq.String}, {
  {ID = 1, TS = "2024-04-01T00:30:00+03:00"},
  {ID = 2, TS = "2024-03-31T21:30:00Z"},
  {ID = 3, TS = "2024-03-31 23:30:00"},
})
local t = a.ts:to_datetime()
local img = t:image{"t"}
img.cnt = A:count{by = t}
img.day = img.t:to_day()
img.txt = img.t:to_string()
return img
