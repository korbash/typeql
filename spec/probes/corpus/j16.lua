local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = require("support")(s, dwh)
local O = tq.file_namespace("output")
local long = string.rep("ab\"\\", 3000)
local D, d = base("D", tq.Integer, {s = tq.String | nil}, {{ID = 1, S = long}, {ID = 2, S = "\0zero"}})
local out = D:with_namespace(O)
out.id = d.id
out.t = tq.tuple(d.s, d.id)
return out
