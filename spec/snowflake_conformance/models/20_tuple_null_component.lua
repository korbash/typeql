local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = require("support")(s, dwh)
local O = tq.file_namespace("output")
local D, d = base("D", tq.Integer, {b = tq.Integer | nil, day = tq.String | nil, amt = tq.Integer | nil}, {
  {ID = 1, B = 1, DAY = "d1", AMT = 10},
  {ID = 2, B = 1, DAY = "d1", AMT = 5},
  {ID = 3, DAY = "d1", AMT = 7},
  {ID = 4, B = 2, AMT = 1},
  {ID = 5, AMT = 100},
  {ID = 6},
  {ID = 7, B = 2},
})
local key = tq.tuple(d.b, d.day)
local img = key:image{"b", "day"}
img.cnt = D:count{by = key}
img.tot = d.amt:sum{by = key}
img.mx = d.amt:max{by = key}
return img
