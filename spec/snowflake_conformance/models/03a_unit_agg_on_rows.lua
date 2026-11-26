local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = require("support")(s, dwh)
local O = tq.file_namespace("output")
local A, a = base("A", tq.Integer, {x = tq.Number, k = tq.Integer}, {
  {ID = 1, X = 0.1, K = 7},
  {ID = 2, X = 0.2, K = 0},
  {ID = 3, X = 1.5, K = 2},
  {ID = 4, X = 1e20, K = 9007199254740993},
})
local out = A:with_namespace(O)
out.id = a.id
out.div = a.k / 2
out.inv = 1 / a.k
out.kx = a.k * a.x
out.mix = a.k + a.x
out.cmp = a.x:lt(a.k)
out.sumx = a.x:sum()
out.avgk = a.k:avg()
return out
