
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
local D, d = base("D", tq.Integer, {x = tq.Number | nil}, {
  {ID = 1, X = 0.1}, {ID = 2, X = 1e21}, {ID = 3, X = 1e-7}, {ID = 4, X = -0.0},
  {ID = 5, X = 10.0}, {ID = 6, X = 1.5}, {ID = 7, X = 123456789.125}, {ID = 8},
  {ID = 9, X = 0.30000000000000004}, {ID = 10, X = 1e300}, {ID = 11, X = -2.5e-10}, {ID = 12, X = 12345678901234567890.0}})
local out = D:with_namespace(O)
out.identifier = d.id.key[1]
out.p = tq.tuple(d.x, d.id.key[1])
out.str = d.x:to_string()
out.mixed = d:case{{d.id.key[1]:gt(100), "txt"}, default = d.x}
return out
