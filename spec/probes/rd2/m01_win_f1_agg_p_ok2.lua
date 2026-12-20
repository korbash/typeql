
local T, F = true, false
local m = tq.use("probe_wfx").build({
  {ID = 1, D = "2026-01-05", OK = T, OK2 = F, G = 1, X = 10, K = 1},
  {ID = 2, D = "bad",        OK = F, OK2 = F, G = 1, X = 20, K = 2},
  {ID = 3, D = "2026-01-03", OK = T, OK2 = T, G = 2, X = 30, K = 3},
  {ID = 4, D = "2026-01-07", OK = F, OK2 = T, G = 2, X = 40, K = 1},
  {ID = 5, D = "bad",        OK = F, OK2 = F, G = 2, X = 50, K = 4},
  {ID = 6,                   OK = T, OK2 = T, G = 1, X = 60, K = 2},
  {ID = 7, D = "2026-01-01", OK = T, OK2 = F, G = 1, X = 70, K = 3}})
local P, p, out, dd, day = m.P, m.p, m.out, m.dd, m.day
local F1 = P:filter(p.ok)
local f1 = F1:with_namespace(m.s)
local F2 = P:filter(p.ok2)
local f2 = F2:with_namespace(m.s)
m.s.F1V = F1
local o = m.s.F1V:with_namespace(m.O)
o.identifier = p.id.key[1]
o.w = f1.d:to_date():lag{order_by = f1.id.key[1]}
o.a = P:case{{p.ok2, dd}}:max{by = p.g}:at(p.g)
return o
