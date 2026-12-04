
local m = tq.use("probe_pbx").build({{ID = 1, X = 4, Y = 7, Z = 1, D = "2026-01-05", E = true}, {ID = 2, X = 9, Y = 8, D = "2026-02-03", E = false}, {ID = 3, Y = 9, Z = 2, E = true}, {ID = 4, X = 1, D = "2026-01-02"}})
local p, P, out, day = m.p, m.P, m.out, m.day
local q = p.d:to_date()
local mo = q:to_month()
local J2 = day("2026-01-02")
local c = mo:eq(J2)
out.a = c:choose(p.x, p.y)
out.b = c:choose(p.y, p.x)
out.c = c:choose(p.x, nil)
return out
