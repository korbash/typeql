
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, E = T, C = F, D = "2026-01-01"},
  {ID = 2, B = T, E = F, C = F, D = "bad"},
  {ID = 3, B = F, E = T, C = T, D = "2026-01-03"},
  {ID = 4, B = T, E = T, C = T, D = "2026-01-02"},
  {ID = 5, B = F, E = F, C = F, D = "bad"},
  {ID = 6, B = F, E = T, C = F, D = "bad"},
  {ID = 7, B = T, E = F, C = T, D = "2026-01-03"}})
local p, P, out = m.p, m.P, m.out
local q = p.d:to_date()
local key = P:case{{p.b, q}}
out.n = p.e:choose(m.cn(key), nil)
out.v = P:case{{p.c, q}}
return out
