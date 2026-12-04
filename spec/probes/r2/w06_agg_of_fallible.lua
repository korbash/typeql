
local m = tq.use("probe_wfx").build(nil)
local P, p, out, dd, day = m.P, m.p, m.out, m.dd, m.day
out.m = p.ok:choose(dd:max{by = p.g}:at(p.g), nil)
return out
