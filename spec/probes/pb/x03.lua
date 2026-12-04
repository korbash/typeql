
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = F, C = T, E = T, D = "2026-01-02"},
  {ID = 2, B = F, C = F, E = T, D = "2026-01-02"},
  {ID = 3, B = F, C = T, E = T},
  {ID = 4, B = T, C = T, E = F, D = "2026-01-05"}})
local p, P, out, day = m.p, m.P, m.out, m.day
local q = p.d:to_date()
local J2 = day("2026-01-02")
local c1 = P:case{{p.c, q}}:eq(J2)
out.c1 = c1
out.a = c1:choose(p.e, p.b)
local c2 = q:eq(J2)
out.c2 = c2
out.b = c2:choose(p.e, p.b)
local c3 = P:case{{p.c, p.e}}
out.c3 = c3
out.c = c3:choose(p.e, p.b)
out.d = P:case{{p.c, q}}:to_month():eq(day("2026-01-01")):choose(p.e, p.b)
return out
