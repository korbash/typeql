
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, E = T, X = 1, D = "2026-01-01"},
  {ID = 2, B = F, E = F, X = 2, D = "2026-01-02"},
  {ID = 3, E = T, X = 3, D = "2026-01-03"},
  {ID = 4, B = T, E = F, X = 0}})
local p, P, out, day = m.p, m.P, m.out, m.day
local q = p.d:to_date()
local D0 = day("2000-01-01")
-- expected rows (hand): id1 2026-01-01, id2 2026-01-02, id3 2026-01-03, id4 2000-01-01
local w = p.b:choose(q, D0)
local g = P:case{{p.b, p.x:eq(p.e:choose(p.x * 2, p.x))}, {p.b, w:eq(D0)}}
local c = q:coalesce(D0)
local x = c:coalesce(P:case{{p.b, c}}:to_month()):coalesce(w:to_month())
out.o = P:case{{g, w}}:coalesce(x)
return out
