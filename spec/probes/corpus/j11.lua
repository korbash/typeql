local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = require("support")(s, dwh)
local O = tq.file_namespace("output")
local D, d = base("D", tq.Integer, {x = tq.Integer | nil}, {{ID = 1, X = 1}})
local out = D:with_namespace(O)
out.id = d.id
out.t1 = tq.tuple{["имя"] = d.x, zeta = 2, alpha = 1, Beta = 3, _u = 4}
return out
