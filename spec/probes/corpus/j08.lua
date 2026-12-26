
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
local D, d = base("D", tq.Integer, {a = tq.Integer | nil, b = tq.String | nil}, {{ID = 1, A = 1, B = "x"}, {ID = 2, A = 2, B = "[1,2]"}, {ID = 3, A = 3}})
local out = D:with_namespace(O)
out.identifier = d.id.key[1]
out.shapes = d:case{{d.id.key[1]:eq(1), tq.tuple{a = d.a, c = 1}}, {d.id.key[1]:eq(2), tq.tuple(d.a, d.b)}, default = tq.tuple{a = d.a, b = d.b}}
out.tup_or_str = d:case{{d.id.key[1]:eq(1), tq.tuple(d.a, d.b)}, default = d.b}
out.tup_or_num = d:case{{d.id.key[1]:eq(1), tq.tuple(d.a, d.b)}, default = d.a}
out.tup_or_unit = d:case{{d.id.key[1]:eq(1), tq.tuple(d.a, d.b)}, default = tq.unit}
return out
