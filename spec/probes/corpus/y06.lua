
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
local D, d = base("D", tq.Integer, {y = tq.Year | nil}, {{ID = 1, Y = "2026-01-01"}, {ID = 2, Y = "1999-01-01"}, {ID = 3}})
local out = D:with_namespace(O)
out.identifier = d.id.key[1]
out.n = d.y:to_number()
out.eq = d.y:to_number():eq(2026)
out.c = d.y:to_number():is(tq.Integer)
local k = d.y:to_number()
out.cnt = D:count{by = k}:at(k)
return out
