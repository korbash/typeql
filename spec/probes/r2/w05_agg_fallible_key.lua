
local m = tq.use("probe_wfx").build(nil)
local P, p, out, dd, day = m.P, m.p, m.out, m.dd, m.day
out.s = p.ok:choose(p.x:sum{by = dd:to_month()}:at(dd:to_month()), nil)
return out
