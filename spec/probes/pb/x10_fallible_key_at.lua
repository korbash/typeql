
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = F, D = "2026-01-02"}, {ID = 2, B = T, C = T, D = "2026-01-02"},
  {ID = 3, B = F, C = T, D = "2026-01-03"}, {ID = 4, B = F, C = F, D = "bad"}, {ID = 5, D = "bad"},
  {ID = 6, B = T, D = "2026-01-03"}})
local p, P, out = m.p, m.P, m.out
local q = p.d:to_date()
local key = P:case{{p.b, q}}
-- hand oracle: key groups among b rows: J2 -> {1,2} cnt 2 ; J3 -> {6} cnt 1 ; others key NULL -> cnt NULL
-- v = q when c: 2 J2, 3 J3 ; else NULL
out.cnt = P:count{by = key}:at(key)
out.v = P:case{{p.c, q}}
return out
