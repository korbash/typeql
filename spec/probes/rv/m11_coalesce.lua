
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local P, p = base("Q", tq.Integer, {d1 = tq.String | nil, d2 = tq.String, ok = tq.Bool, k = tq.Integer}, {
  {ID = 1, D1 = "2026-01-01", D2 = "bad",        OK = false, K = 1},
  {ID = 2,                    D2 = "2026-02-02", OK = true,  K = 2},
  {ID = 3,                    D2 = "2026-03-03", OK = false, K = 3},
})
local d2 = p.d2:to_date()
local out = P:with_namespace(tq.file_namespace("output"))
out.identifier = p.id.key[1]
out.c = p.d1:to_date():coalesce(d2)
out.e = p.ok:choose(d2, nil)
out.f = P:case{{p.k:eq(2), d2:to_month()}, {p.k:eq(3), d2}, default = tq.value(tq.Day, "2000-01-01")}
return out
