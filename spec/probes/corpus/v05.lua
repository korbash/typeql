
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
s.K = tq.dimension()
local k = s.K:with_namespace(s)
k:declare("id", tq.product{a = tq.Integer, b = tq.String}, {inverse = true})
k:declare("label", tq.String | nil)
local t = tq.catalog{schema = s.K, rows = {{A = 1, B = "x", LABEL = 'L"1'}, {A = 2, B = "y"}}}
t.A = k.id.a; t.B = k.id.b; t.LABEL = k.label
dwh.K = t; k:require_storage{from = {dwh.K}}
s.K._value = k.label
local D, d = base("D", tq.Integer, {r = tq.Integer | nil, kb = tq.String | nil}, {{ID = 1, R = 1, KB = "x"}, {ID = 2, R = 2, KB = "y"}})
local out = D:with_namespace(O)
out.id = d.id
out.kref = k.id:inverse(tq.tuple{a = d.r, b = d.kb})
out.t = tq.tuple(k.id:inverse(tq.tuple{a = d.r, b = d.kb}), d.id)
return out
