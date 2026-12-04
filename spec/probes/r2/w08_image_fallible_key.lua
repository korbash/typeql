
local m = tq.use("probe_wfx").build(nil)
local P, p, out, dd, day = m.P, m.p, m.out, m.dd, m.day
local I = dd:to_month():image()
I.n = p.x:sum{by = dd:to_month()}
return I
