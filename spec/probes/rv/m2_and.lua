local c = tq.use("probe_common").build(); local s, P, p, O = c.s, c.P, c.p, c.O
local jan2 = tq.value(tq.Day, "2026-01-02")
local a = p.d1:to_date()
local b = p.d2:to_date()
s.F = P:filter(a:eq(jan2):and_(b:gt(jan2)))
local f = s.F:with_namespace(s)
local out = s.F:with_namespace(O)
out.identifier = f.id.key[1]
out.a = f.d1:to_date()
out.b = f.d2:to_date()
return out
