
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = F, D = "2026-01-02"},
  {ID = 2, B = T, C = F, D = "2026-01-03"},
  {ID = 3, B = F, C = T, D = "2026-01-02"},
  {ID = 4, B = F, C = T, D = "2026-01-09"},
  {ID = 5, B = F, C = F, D = "bad"},
  {ID = 6, B = F, C = F, D = "bad"},
  {ID = 7, B = T, C = F, D = "2026-01-02"}})
local p, P, out = m.p, m.P, m.out
local q = p.d:to_date()
local key = P:case{{p.b, q}}
out.cnt = P:count{by = key}:at(key)
out.n = m.cn(key)
out.v = P:case{{p.c, q}}
return out
