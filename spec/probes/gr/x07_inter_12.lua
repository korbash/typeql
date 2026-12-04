
local T, F = true, false
local m = tq.use("probe_pbx").build({{ID = 1, X = 0, Y = 0, K = 1, C = true, B = true, D = "2026-01-05", D2 = "2026-01-02"}, {ID = 2, X = 5, Y = 1, K = 2, C = false, B = true, D = "2026-01-05", D2 = "2026-01-01"}, {ID = 3, X = 9, Y = 3, K = 3, D = "2026-02-03"}, {ID = 4, X = 13, Y = 20, K = 4, C = true, B = false}, {ID = 5, X = 20, Y = -4, C = false, D = "2026-01-01", D2 = "2026-01-03"}, {ID = 6, Y = 1, K = 1, B = true}})
local p, P, out = m.p, m.P, m.out
local q, q2 = p.d:to_date(), p.d2:to_date()
local N = 12
local v = q
for i = 1, N do if i % 2 == 1 then v = P:case{{p.c, v}}:coalesce(q2:to_month()) else v = P:case{{p.b, v}}:coalesce(q:to_month()) end end
out.v = v
return out
