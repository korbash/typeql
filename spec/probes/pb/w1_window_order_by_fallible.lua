
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {B = T, X = 10, D = "2026-01-03", D2 = "bad", G = 1, ID = 1},
  {B = T, X = 20, D = "2026-01-01", D2 = "bad", G = 1, ID = 2},
  {B = F, X = 30, D = "bad", D2 = "bad", G = 1, ID = 3},
  {B = T, X = 40, D = "2026-01-02", D2 = "bad", G = 2, ID = 4},
  {X = 50, D = "bad", D2 = "bad", G = 2, ID = 5},
  {B = T, X = 60, D = "2026-01-05", D2 = "bad", G = 2, ID = 6},
  {B = F, X = 70, D = "bad", D2 = "bad", G = 1, ID = 7}})
local p, P, out, day = m.p, m.P, m.out, m.day
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
local ok = P:case{{p.b, 1}}
out.l = p.x:lag{partition_by = ok, order_by = P:case{{p.b, q}}}
out.v = P:case{{p.b, q:to_month()}}
return out
