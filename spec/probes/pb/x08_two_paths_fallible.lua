
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = T, K = 1, K2 = 1},
  {ID = 2, B = T, C = F, K = 1, K2 = 2},
  {ID = 3, B = F, C = T, K = 2, K2 = 1},
  {ID = 4, C = F, K = 2, K2 = 2},
  {ID = 5, B = T, K = 3, K2 = 2}},
  {{ID = 1, UD = "2026-01-02", NAME = "u1", BK = 2}, {ID = 2, UD = "bad", NAME = "u2", BK = 3}, {ID = 3, NAME = "u3", BK = 1}})
local p, P, out = m.p, m.P, m.out
local bu = p.buyer:with_namespace(m.s)
local se = p.seller:with_namespace(m.s)
-- buyer date requested only when b; seller date only when c; u2 ("bad") is reached only on unrequested paths
-- hand oracle: a: 1 J2, 2 J2, 3 NULL, 4 NULL, 5 NULL(u3 no date) ; c: 1 J2, 2 NULL, 3 J2, 4 NULL, 5 NULL
-- n: names of both always: buyer..seller
out.a = P:case{{p.b, bu.ud:to_date()}}
out.c = P:case{{p.c, se.ud:to_date()}}
out.n = bu.name
return out
