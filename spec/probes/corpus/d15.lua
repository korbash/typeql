
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
s.K = tq.dimension{key = tq.product{a = tq.Integer, b = tq.String}}
local k = s.K:with_namespace(s)

k:declare("v", tq.Integer)
local t = tq.catalog{schema = s.K, rows = {{A = 1, B = "x", V = 10}, {A = 2, B = "y", V = 20}}}
t.A = k.id.key.a; t.B = k.id.key.b; t.V = k.v
dwh.K = t; k:require_storage{from = {dwh.K}}
local D, d = base("D", tq.Integer, {r = tq.Integer | nil, kb = tq.String | nil}, {{ID = 1, R = 1, KB = "x"}, {ID = 2, R = 2, KB = "x"}, {ID = 3, R = 3}, {ID = 4}})
local ref = k.id.key:inverse(tq.tuple{a = d.r, b = d.kb})
local out = D:with_namespace(O)
out.identifier = d.id.key[1]
out.has = ref:is_not()
out.v = ref:with_namespace(s).v
out.n = D:count{by = ref}:at(ref)
return out
