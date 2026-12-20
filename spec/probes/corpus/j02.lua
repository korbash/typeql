
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
local D, d = base("D", tq.Integer, {n = tq.Integer | nil}, {
  {ID = 1, N = 9007199254740993}, {ID = 2, N = 9223372036854775807}, {ID = 3, N = -9223372036854775807 - 1},
  {ID = 4, N = -5}, {ID = 5, N = 0}, {ID = 6}, {ID = 7, N = 9007199254740992}})
local out = D:with_namespace(O)
out.identifier = d.id.key[1]
out.p = tq.tuple(d.n, d.id.key[1])
out.s = d.n:to_string()
return out
