
local m = tq.use("probe_wfx").build(nil)
local P, p, out, dd, day = m.P, m.p, m.out, m.dd, m.day
out.w = p.ok:choose(dd:lag{order_by = p.id.key[1]}, nil)
out.x = p.ok:choose(dd, nil)
out.y = p.ok2:choose(dd:to_month(), nil)
return out
