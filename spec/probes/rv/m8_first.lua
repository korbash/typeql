
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local P, p = base("W", tq.Integer, {d = tq.String, ok = tq.Bool, g = tq.Integer}, {
  {ID = 1, D = "2026-03-01", OK = false, G = 1},
  {ID = 2, D = "2026-02-01", OK = true,  G = 1},
  {ID = 3, D = "2026-05-01",        OK = false, G = 1},
  {ID = 4, D = "2026-04-01", OK = false, G = 1},
})
local d = p.d:to_date()
local out = P:with_namespace(tq.file_namespace("output"))
out.identifier = p.id.key[1]
out.w = p.ok:choose(d:first_value{partition_by = p.g, order_by = p.id.key[1]}, nil)
out.x = p.ok:choose(d, nil)
return out
