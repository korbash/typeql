local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = require("support")(s, dwh)
local O = tq.file_namespace("output")
local D, d = base("D", tq.Integer, {b = tq.Bool | nil}, {{ID = 1, B = true}, {ID = 2, B = false}, {ID = 3}})
local key = tq.tuple(d.id, d.b, tq.unit)
local I = key:image{"x", "y", "z"}
I.n = D:count{by = key}
return I
