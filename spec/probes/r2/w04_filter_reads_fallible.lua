
local m = tq.use("probe_wfx").build(nil)
local P, p, out, dd, day = m.P, m.p, m.out, m.dd, m.day
local F = P:filter(dd:gt(day("2026-02-15")))
local o = m.view(F)
local fv = F:with_namespace(m.s)
o.w = fv.ok:choose(fv.d:to_date():lag{order_by = fv.id.key[1]}, nil)
return o
