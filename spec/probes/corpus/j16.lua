
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
local long = string.rep("ab\"\\", 3000)
local D, d = base("D", tq.Integer, {s = tq.String | nil}, {{ID = 1, S = long}, {ID = 2, S = "\0zero"}})
local out = D:with_namespace(O)
out.identifier = d.id.key[1]
out.t = tq.tuple(d.s, d.id.key[1])
return out
