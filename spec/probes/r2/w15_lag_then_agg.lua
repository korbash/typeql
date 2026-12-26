
local m = tq.use("probe_wfx").build(nil)
local P, p, out, dd, day = m.P, m.p, m.out, m.dd, m.day
local l = dd:lag{order_by = p.id.key[1]}
out.m = p.ok:choose(l:max{by = p.g}:at(p.g), nil)
return out
