
local m = tq.use("probe_wfx").build(nil)
local P, p, out, dd, day = m.P, m.p, m.out, m.dd, m.day
local inner = p.ok2:choose(dd:lag{order_by = p.id.key[1]}, nil)
out.w = p.ok:choose(inner:lag{order_by = p.id.key[1]}, nil)
return out
