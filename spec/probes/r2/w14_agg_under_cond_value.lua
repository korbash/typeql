
local m = tq.use("probe_wfx").build(nil)
local P, p, out, dd, day = m.P, m.p, m.out, m.dd, m.day
out.s = p.ok:choose(p.ok2:choose(dd, nil):max{by = p.g}:at(p.g), nil)
return out
