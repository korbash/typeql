
local m = tq.use("probe_pbx").build({},
  {{ID = 1, UD = "2026-01-02", NAME = "u1", BK = 2, UX = 1}, {ID = 2, UD = "bad", NAME = "u2", BK = 1, UX = 0}, {ID = 3, UD = "2026-01-03", NAME = "u3", BK = 1, UX = 1}})
local u = m.u
local o = m.U:with_namespace(m.O)
o.identifier = u.id.key[1]
local boss = u.boss:with_namespace(m.s)
-- own date requested when ux = 1 ; boss date requested when boss.ux = 1 ; u2 date is never requested
-- hand oracle: id1: own J2, boss(u2) ux 0 -> NULL ; id2: own NULL (ux 0), boss u1 ux1 -> J2 ; id3: own 2026-01-03, boss u1 -> J2
o.own = m.U:case{{u.ux:eq(1), u.ud:to_date()}}
o.bd = m.U:case{{boss.ux:eq(1), boss.ud:to_date()}}
return o
