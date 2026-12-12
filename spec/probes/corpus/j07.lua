
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
local U, u = base("U", tq.Integer, {name = tq.String}, {{ID = 1, NAME = "ann"}, {ID = 2, NAME = 'b"ob'}})
U._value = u.name
local V, v = base("V", tq.Integer, {name = tq.String}, {{ID = 1, NAME = "vv"}})
s.K = tq.dimension()
local k = s.K:with_namespace(s)
k:declare("id", tq.product{a = tq.Integer, b = tq.String}, {inverse = true})
local t = tq.catalog{schema = s.K, rows = {{A = 1, B = "x"}, {A = 2, B = 'y"'}}}
t.A = k.id.a; t.B = k.id.b
dwh.K = t; k:require_storage{from = {dwh.K}}
local D, d = base("D", tq.Integer, {r = tq.Integer | nil, kb = tq.String | nil}, {{ID = 1, R = 1, KB = "x"}, {ID = 2, R = 2, KB = 'y"'}, {ID = 3, R = 3}})
local out = D:with_namespace(O)
out.id = d.id
out.uref = tq.tuple(u.id:inverse(d.r), d.id)
out.vref = tq.tuple{v = v.id:inverse(d.r), i = d.id}
out.kref = tq.tuple(k.id:inverse(tq.tuple{a = d.r, b = d.kb}), d.id)
out.kplain = k.id:inverse(tq.tuple{a = d.r, b = d.kb})
out.vplain = v.id:inverse(d.r)
return out
