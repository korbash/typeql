
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, D = "2026-01-02"},
  {ID = 2, B = F, D = "2026-01-03"},
  {ID = 3, D = "bad"},
  {ID = 4, B = T, D = "2026-01-02"},
  {ID = 5, B = F, D = "2026-01-01"},
  {ID = 6, D = "bad"}})
local p, P, out = m.p, m.P, m.out
local q = p.d:to_date()
local key = P:case{{p.b, q}}
out.cnt = P:count{by = key}:at(key)
out.v = P:case{{p.b:not_(), q}}
return out
