
local T, F = true, false
local m = tq.use("probe_pbx").build({
})
local p, P, out, day = m.p, m.P, m.out, m.day
local q, q2 = p.d:to_date(), p.d2:to_date()
local J1, J2, J3, D0 = day("2026-01-01"), day("2026-01-02"), day("2026-01-03"), day("2000-01-01")
local o = tq.Unit:with_namespace(m.O)
o.c = P:count()
o.s = p.x:sum()
o.mx = (p.x * 2):max()
return o
