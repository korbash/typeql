
local m = tq.use("probe_wfx").build({
  {ID = 1, D = "bad", OK = false, OK2 = true, G = 1, X = 10, K = 1},
  {ID = 2, D = "2026-02-01", OK = true, OK2 = false, G = 1, X = 20, K = 2},
  {ID = 4, D = "2026-04-01", OK = true, OK2 = true, G = 2, X = 40, K = 4}})
local P, p, out, dd, day = m.P, m.p, m.out, m.dd, m.day
local inner = p.ok2:choose(dd:lag{order_by = p.id.key[1]}, nil)
out.w = p.ok:choose(inner:lag{order_by = p.id.key[1]}, nil)
return out
