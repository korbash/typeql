
local m = tq.use("probe_wfx").build(nil)
local P, p, out, dd, day = m.P, m.p, m.out, m.dd, m.day
out.w = p.ok:choose(dd:lag{partition_by = p.g, order_by = p.id.key[1]}, nil)
return out
