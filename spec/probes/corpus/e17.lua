
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
s.K = tq.dimension{key = tq.product{a = tq.Number, b = tq.String}}
local k = s.K:with_namespace(s)

k:declare("v", tq.Integer)
local t = tq.catalog{schema = s.K, rows = {{A = 1, B = "x", V = 10}, {A = 2.5, B = "y", V = 20}}}
t.A = k.id.key.a; t.B = k.id.key.b; t.V = k.v
dwh.K = t; k:require_storage{from = {dwh.K}}
local D, d = base("D", tq.Integer, {r = tq.Integer | nil, x = tq.Number | nil}, {{ID = 1, R = 1, X = 1.0}, {ID = 2, R = 2, X = 2.5}, {ID = 3, R = 3, X = 1.0000000001}})
local out = D:with_namespace(O)
out.identifier = d.id.key[1]
out.vi = k.id.key:inverse(tq.tuple{a = d.r, b = "x"}):with_namespace(s).v
out.vn = k.id.key:inverse(tq.tuple{a = d.x, b = d:case{{d.id.key[1]:eq(2), "y"}, default = "x"}}):with_namespace(s).v
return out
