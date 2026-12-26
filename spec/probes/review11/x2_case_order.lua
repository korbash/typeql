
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
local E, e = base("E", tq.Integer, {a = tq.Bool | nil, b = tq.Bool | nil, d1 = tq.String | nil, d2 = tq.String | nil}, {
  {ID = 1, A = true, B = true, D1 = "2026-01-01", D2 = "bad"},
  {ID = 2, A = false, B = true, D1 = "2026-01-01", D2 = "2026-01-02"},
  {ID = 3, B = true, D1 = "2026-01-02", D2 = "2026-01-01"},
  {ID = 4, A = false, B = false, D1 = "bad", D2 = "bad"},
  {ID = 5, A = false, D1 = "bad", D2 = "bad"},
  {ID = 6, A = true, B = false, D1 = "2026-01-02", D2 = "bad"},
  {ID = 7, A = false, B = true, D1 = "2026-01-02", D2 = "2026-01-01"}})
local K1, K2 = K(e.d1), K(e.d2)
local out = E:with_namespace(O)
out.identifier = e.id.key[1]
-- K1 read when a; K2 read when not(a true) and b and K1 = one
out.x = E:case{{e.a, K1}, {e.b, E:case{{K1:eq("one"), K2}, default = "m"}}, default = "zz"}
-- K1 read when (a not true) and b and K2 = one: ring K1 <-> K2 inside the b arm
out.y = E:case{{e.a, "first"}, {e.b, E:case{{K2:eq("one"), K1}, default = "n"}}, default = "zz"}
return out
