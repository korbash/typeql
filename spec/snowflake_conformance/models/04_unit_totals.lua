local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = require("support")(s, dwh)
local O = tq.file_namespace("output")
local A, a = base("A", tq.Integer, {x = tq.Number | nil, k = tq.Integer}, {
  {ID = 1, X = 0.1, K = 1},
  {ID = 2, X = 0.2, K = 2},
  {ID = 3, K = 2},
  {ID = 4, X = 1e20, K = 9007199254740993},
})
local none = A:filter(a.k:gt(100000000000000000000))
local out = tq.Unit:with_namespace(O)
out.sumx = a.x:sum()
out.avgk = a.k:avg()
out.avgx = a.x:avg()
out.cnt = A:count()
out.uniqk = a.k:uniq()
out.cnt_none = none:count()
out.sum_none = none:with_namespace(s).k:sum()
out.min_none = none:with_namespace(s).k:min()
return out
