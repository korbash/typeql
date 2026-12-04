
local T, F = true, false
local m = tq.use("probe_pbx").build({
  {ID = 1, B = T, C = F, D = "2026-01-02"},
  {ID = 2, B = T, C = F, D = "2026-01-03"},
  {ID = 3, B = F, C = T, D = "2026-01-02"},
  {ID = 4, B = F, C = F, D = "bad"},
  {ID = 5, B = F, C = T, D = "bad"},
  {ID = 6, B = T, C = T, D = "2026-01-02"}})
local p, P, out = m.p, m.P, m.out
local q = p.d:to_date()
local key = P:case{{p.b, q}}
local Sel = P:filter(m.cn(key):eq("jan2"))
local o = m.view(Sel)
local sv = Sel:with_namespace(m.s)
o.n = m.cn(key)
o.v = sv.c:choose(sv.d:to_date(), nil)
return o
