local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, E = T, X = 6, Y = 1, Z = 2, D = "2026-01-01", D2 = "2026-01-03", G = 1, K = 1, K2 = 2},
  {ID = 2, B = T, C = F, E = F, X = 5, Y = 2, Z = 0, D = "2026-01-02", D2 = "bad", G = 1, K = 2, K2 = 1},
  {ID = 3, B = F, C = T, X = 4, Y = 3, Z = 3, D = "2026-01-03", D2 = "bad", G = 2, K = 3, K2 = 9},
  {ID = 4, B = F, C = F, E = T, Y = 4, Z = 1, D = "2026-01-01", D2 = "2026-01-01", G = 2, K = 4},
  {ID = 5, C = T, E = F, X = 9, Z = 0, D = "bad", D2 = "bad", G = 3, K = 9, K2 = 3},
  {ID = 6, B = T, X = 0, Y = 6, D = "bad", D2 = "bad", G = 3, K2 = 1},
  {ID = 7, B = F, C = T, E = T, X = 8, Y = 7, Z = 4, D2 = "2026-01-02", K = 2, K2 = 2},
  {ID = 8, E = T, X = 3, Y = -1, Z = 3, D = "2026-01-02", D2 = "2026-01-02", G = 1, K = 1, K2 = 4}})
local p, P, out, day = m.p, m.P, m.out, m.day
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
local o = out
o.a = p.g:lt(3):and_((p.x * 2):gt(-1)):and_(q:gt(day("2025-12-02"))):and_((p.x * 2):gt(-3)):and_(q:gt(day("2025-12-04"))):and_((p.x * 2):gt(-5)):and_(q:gt(day("2025-12-06"))):and_((p.x * 2):gt(-7)):and_(q:gt(day("2025-12-08"))):and_((p.x * 2):gt(-9)):and_(q:gt(day("2025-12-10"))):and_((p.x * 2):gt(-11)):and_(q:gt(day("2025-12-12"))):and_((p.x * 2):gt(-13)):and_(q:gt(day("2025-12-14"))):and_((p.x * 2):gt(-15)):and_(q:gt(day("2025-12-16"))):and_((p.x * 2):gt(-17)):and_(q:gt(day("2025-12-18"))):and_((p.x * 2):gt(-19)):and_(q:gt(day("2025-12-20"))):and_((p.x * 2):gt(-21)):and_(q:gt(day("2025-12-22"))):and_((p.x * 2):gt(-23)):and_(q:gt(day("2025-12-24"))):and_((p.x * 2):gt(-25)):and_(q:gt(day("2025-12-26"))):and_((p.x * 2):gt(-27)):and_(q:gt(day("2025-12-28"))):and_((p.x * 2):gt(-29)):and_(q:gt(day("2025-12-02"))):and_((p.x * 2):gt(-31)):and_(q:gt(day("2025-12-04")))
return o
