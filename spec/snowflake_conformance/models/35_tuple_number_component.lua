local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = require("support")(s, dwh)
local O = tq.file_namespace("output")
local D, d = base("D", tq.Integer, {g = tq.String, x = tq.Number, k = tq.Integer}, {
  {ID = 1, G = "a", X = 0.5, K = 9007199254740993},
  {ID = 2, G = "a", X = 0.5, K = 9007199254740993},
  {ID = 3, G = "a", X = 2.75, K = 9007199254740992},
  {ID = 4, G = "b", X = 1e-7, K = 1},
})
local key = tq.tuple(d.g, d.x, d.k)
local img = key:image{"g", "x", "k"}
img.n = D:count{by = key}
img.x2 = img.x * 2
img.xs = img.x:to_string()
return img
