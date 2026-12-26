
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
s.K = tq.dimension{key = tq.product{a = tq.Integer, b = tq.String}}
local k = s.K:with_namespace(s)

k:declare("label", tq.String | nil)
local t = tq.catalog{schema = s.K, rows = {{A = 1, B = "x", LABEL = 'L"1'}, {A = 2, B = "y"}}}
t.A = k.id.key.a; t.B = k.id.key.b; t.LABEL = k.label
dwh.K = t; k:require_storage{from = {dwh.K}}
local D, d = base("D", tq.Integer, {r = tq.Integer | nil, kb = tq.String | nil}, {{ID = 1, R = 1, KB = "x"}, {ID = 2, R = 2, KB = "y"}})
local out = D:with_namespace(O)
out.identifier = d.id.key[1]
out.kref = k.id.key:inverse(tq.tuple{a = d.r, b = d.kb}):with_namespace(s).label
out.t = tq.tuple(k.id.key:inverse(tq.tuple{a = d.r, b = d.kb}):with_namespace(s).label, d.id.key[1])
return out
