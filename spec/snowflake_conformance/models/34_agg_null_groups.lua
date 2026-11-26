local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = require("support")(s, dwh)
local O = tq.file_namespace("output")
local D, d = base("D", tq.Integer, {g = tq.String, v = tq.Integer | nil, s = tq.String | nil, b = tq.Bool | nil}, {
  {ID = 1, G = "allnull"}, {ID = 2, G = "allnull"},
  {ID = 3, G = "zeros", V = 0, S = "", B = false}, {ID = 4, G = "zeros", V = 0, S = "", B = false},
  {ID = 5, G = "mixed", V = 3, S = "b", B = true}, {ID = 6, G = "mixed", S = "a", B = false},
})
local img = d.g:image{"g"}
img.n = D:count{by = d.g}
img.sum_v = d.v:sum{by = d.g}
img.avg_v = d.v:avg{by = d.g}
img.uniq_v = d.v:uniq{by = d.g}
img.uniq_b = d.b:uniq{by = d.g}
img.min_s = d.s:min{by = d.g}
img.max_s = d.s:max{by = d.g}
return img
