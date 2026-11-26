local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
local base = require("support")(s, dwh)
local O = tq.file_namespace("output")
local A, a = base("A", tq.Integer, {x = tq.Number}, {
  {ID = 1, X = 9223372036854775807},
  {ID = 2, X = 1e-20},
  {ID = 3, X = 0.1},
  {ID = 4, X = 1.0 / 3.0},
})
local out = A:with_namespace(O)
out.id = a.id
out.x = a.x
out.pos = a.x:gt(0)
out.txt = a.x:to_string()
return out
