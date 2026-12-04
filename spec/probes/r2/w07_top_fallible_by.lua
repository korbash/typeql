
local m = tq.use("probe_wfx").build(nil)
local P, p, out, dd, day = m.P, m.p, m.out, m.dd, m.day
out.t = p.ok:choose(p.g:top{by = p.x / p.k, limit = 1}, nil)
return out
