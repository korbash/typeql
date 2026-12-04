
local T, F = true, false
local m = tq.use("probe_pbx").build({{ID = 1, C = T, D = "2026-01-05"}, {ID = 2, C = F, D = "2026-01-05"}, {ID = 3, D = "2026-02-03"}, {ID = 4, C = T}})
local p, P, out = m.p, m.P, m.out
local q = p.d:to_date()
-- hand oracle: v = q when c is TRUE, else q:to_month(); id1 2026-01-05, id2 2026-01-01, id3 2026-02-01, id4 NULL
local v = q
for i = 1, 32 do v = P:case{{p.c, v}}:coalesce(q:to_month()) end
out.v = v
return out
