
local m = tq.use("probe_wfx").build({
  {ID = 1, D = "bad", OK = false, OK2 = true, G = 1, X = 10, K = 1},
  {ID = 2, D = "2026-02-01", OK = true, OK2 = false, G = 1, X = 20, K = 2},
  {ID = 3, D = "2026-03-01", OK = true, OK2 = true, G = 1, X = 30, K = 2},
  {ID = 4, D = "2026-04-01", OK = true, OK2 = true, G = 2, X = 40, K = 4}})
local P, p, out, dd, day = m.P, m.p, m.out, m.dd, m.day
local F = P:filter(p.ok:and_(dd:gt(day("2026-01-15"))))
local o = m.view(F)
local fv = F:with_namespace(m.s)
o.w = fv.ok2:choose(fv.d:to_date():lag{order_by = fv.id.key[1]}, nil)
return o
