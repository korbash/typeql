local c = tq.use("probe_common").build(); local s, P, p, O = c.s, c.P, c.p, c.O
local jan2 = tq.value(tq.Day, "2026-01-02")
s.F1 = P:filter(p.d1:to_date():eq(jan2))
local f1 = s.F1:with_namespace(s)
s.F2 = s.F1:filter(f1.d2:to_date():gt(jan2))
local f2 = s.F2:with_namespace(s)
local out = s.F2:with_namespace(O)
out.identifier = f2.id.key[1]
out.a = f2.d1:to_date()
out.b = f2.d2:to_date()
return out
