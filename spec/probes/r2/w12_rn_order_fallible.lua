
local m = tq.use("probe_wfx").build(nil)
local P, p, out, dd, day = m.P, m.p, m.out, m.dd, m.day
out.r = p.ok:choose(p.id.key[1]:row_number{partition_by = p.g, order_by = dd}, nil)
return out
