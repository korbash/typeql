
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local Cal, cal = base("Cal", tq.Day, {name = tq.String}, {
  {ID = tq.value(tq.Day, "2026-01-01"), NAME = "one"}, {ID = tq.value(tq.Day, "2026-01-02"), NAME = "two"}})
local Num, num = base("Num", tq.Integer, {name = tq.String}, {{ID = 1, NAME = "one"}, {ID = 2, NAME = "two"}, {ID = 3, NAME = "three"}})
local function K(x) return cal.id.key[1]:inverse(x:to_date()):with_namespace(s).name end
local function N(x) return num.id.key[1]:inverse(x):with_namespace(s).name end
local O = tq.file_namespace("output")
local E, e = base("E", tq.Integer, {t = tq.Bool | nil, u = tq.Bool | nil, d1 = tq.String | nil, d2 = tq.String | nil}, {
  {ID = 1, T = true, U = true, D1 = "2026-01-01", D2 = "2026-01-01"},
  {ID = 2, T = true, U = false, D1 = "2026-01-01", D2 = "bad"},
  {ID = 3, T = false, U = true, D1 = "2026-01-02", D2 = "2026-01-01"},
  {ID = 4, D1 = "bad", D2 = "bad"},
  {ID = 5, T = true, U = true, D1 = "2026-01-02", D2 = "2026-01-02"},
  {ID = 6, T = false, U = true, D1 = "2026-01-01", D2 = "2026-01-02"},
  {ID = 7, U = true, D1 = "2026-01-01", D2 = "2026-01-01"}})
-- V: t and K1 = one, or u and K2 = one (each key guarded)
s.V = E:filter(E:case{{e.t, K(e.d1):eq("one")}, default = false}:or_(E:case{{e.u, K(e.d2):eq("one")}, default = false}))
local v = s.V:with_namespace(s)
local out = s.V:with_namespace(O)
out.identifier = v.id.key[1]
out.k1 = E:case{{v.t, K(v.d1)}}
out.k2 = E:case{{v.u:and_(K(v.d1):eq("one")), K(v.d2)}, {v.u:and_(v.t:not_()), K(v.d2)}}
return out
