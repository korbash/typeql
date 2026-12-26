
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
local D, d = base("D", tq.Integer, {b = tq.Bool | nil}, {{ID = 1, B = true}, {ID = 2, B = false}, {ID = 3}})
local out = D:with_namespace(O)
out.identifier = d.id.key[1]
out.t3 = tq.tuple(d.id.key[1], d.b, tq.unit)
out.t3n = tq.tuple(tq.tuple(d.id.key[1], d.b), tq.unit)
out.eq = tq.tuple(d.id.key[1], d.b, tq.unit):eq(tq.tuple(tq.tuple(d.id.key[1], d.b), tq.unit))
return out
