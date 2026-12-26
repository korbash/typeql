
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = F, D = "2026-01-02"},
  {ID = 2, B = T, D = "2026-01-03"},
  {ID = 3, B = F, D = "2026-01-01"},
  {ID = 4, B = T, D = "2026-01-09"},
  {ID = 5, B = T}})
local p, P, out = m.p, m.P, m.out
local q = p.d:to_date()
out.n = p.b:choose(m.cn(q:lag{order_by = p.id.key[1]}), nil)
out.r = p.b:choose(q:lag{order_by = p.id.key[1]}, nil)
return out
