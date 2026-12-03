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
out.t1 = tq.tuple{["with space"] = d.x}
return out
