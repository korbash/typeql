
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = F, E = T, D = "2026-01-01"},
  {ID = 2, B = T, C = T, E = F, D = "2026-01-02"},
  {ID = 3, B = T, C = T, E = T, D = "2026-01-02"},
  {ID = 4, B = F, C = T, E = F, D = "2026-01-03"},
  {ID = 5, B = F, C = F, E = T, D = "bad"},
  {ID = 6, B = F, C = T, E = T, D = "bad"},
  {ID = 7, B = F, C = F, E = F, D = "bad"}})
local p, P, out = m.p, m.P, m.out
local q = p.d:to_date()
local key = P:case{{p.b, q}}
out.n = p.e:choose(m.cn(key), nil)
out.cnt = p.c:choose(P:count{by = key}:at(key), nil)
out.v = P:case{{p.c:and_(p.e:not_()), q}}
return out
