local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = require("support")(s, dwh)
local O = tq.file_namespace("output")
local D, d = base("D", tq.Integer, {k = tq.Integer, x = tq.Number}, {
  {ID = 1, K = 9223372036854775807, X = 0.1},
  {ID = 2, K = 9223372036854775807, X = 0.2},
  {ID = 3, K = -1, X = 0.3},
})
local out = tq.Unit:with_namespace(O)
out.sk = d.k:sum()
out.mk = (d.k * 10):max()
out.ak = d.k:avg()
out.sx = d.x:sum()
out.sxeq = d.x:sum():eq(0.6)
return out
