
local m = tq.use("probe_wfx").build(nil)
local P, p, out, dd, day = m.P, m.p, m.out, m.dd, m.day
out.w = p.ok:choose(p.x:lag{partition_by = p.ok2:choose(dd:to_month(), nil), order_by = p.id.key[1]}, nil)
return out
