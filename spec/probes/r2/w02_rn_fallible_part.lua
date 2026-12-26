
local m = tq.use("probe_wfx").build(nil)
local P, p, out, dd, day = m.P, m.p, m.out, m.dd, m.day
out.r = p.ok:choose(p.id.key[1]:row_number{partition_by = dd:to_month(), order_by = p.id.key[1]}, nil)
return out
