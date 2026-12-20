local c = tq.use("probe_common").build(); local s, P, p, O = c.s, c.P, c.p, c.O
local jan2 = tq.value(tq.Day, "2026-01-02")
local a = p.d1:to_date()
local b = p.d2:to_date()
local out = P:with_namespace(O)
out.identifier = p.id.key[1]
out.x = a:eq(jan2):choose(b:to_month(), nil)
out.y = P:case{{p.k:eq(1), b}, default = tq.value(tq.Day, "2000-01-01")}
out.z = a:eq(jan2):choose(b:gt(jan2), false)
return out
