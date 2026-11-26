local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = require("support")(s, dwh)
local O = tq.file_namespace("output")
local D, d = base("D", tq.Integer, {name = tq.String, flag = tq.Bool, amt = tq.Integer}, {
  {ID = 1, NAME = "all", FLAG = true, AMT = 1},
  {ID = 2, NAME = "x", FLAG = false, AMT = 2},
  {ID = 3, NAME = "y", FLAG = false, AMT = 4},
  {ID = 4, NAME = "x", FLAG = true, AMT = 8},
})
local key = D:case{{d.flag, d.name}, default = tq.unit}
local img = key:image{"k"}
img.n = D:count{by = key}
img.amt = d.amt:sum{by = key}
img.is_unit = img.k:is(tq.Unit)
return img
