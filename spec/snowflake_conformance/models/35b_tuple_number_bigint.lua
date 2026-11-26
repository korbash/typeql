local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = require("support")(s, dwh)
local O = tq.file_namespace("output")
local D, d = base("D", tq.Integer, {g = tq.String, x = tq.Number}, {
  {ID = 1, G = "a", X = 9007199254740993},
  {ID = 2, G = "a", X = 9007199254740992},
})
local key = tq.tuple(d.g, d.x)
local img = key:image{"g", "x"}
img.n = D:count{by = key}
img.delta = img.x - 9007199254740992
img.eq = img.x:eq(9007199254740993)
return img
