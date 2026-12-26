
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
local E, e = base("E", tq.Integer, {a = tq.Bool | nil, b = tq.Bool | nil, c = tq.Bool | nil, d1 = tq.String | nil, d2 = tq.String | nil, d3 = tq.String | nil}, {
  {ID = 1, A = true, B = true, C = false, D1 = "2026-01-01", D2 = "2026-01-02", D3 = "bad"},
  {ID = 2, A = false, B = true, C = true, D1 = "2026-01-02", D2 = "2026-01-01", D3 = "2026-01-01"},
  {ID = 3, A = true, B = true, C = true, D1 = "2026-01-01", D2 = "2026-01-01", D3 = "2026-01-02"},
  {ID = 4, A = true, B = false, C = true, D1 = "bad", D2 = "bad", D3 = "bad"},
  {ID = 5, B = true, D1 = "bad", D2 = "bad", D3 = "bad"},
  {ID = 6, A = true, C = true, B = true, D1 = "2026-01-02", D2 = "2026-01-01", D3 = "2026-01-01"},
  {ID = 7, A = false, B = true, C = true, D1 = "2026-01-02", D2 = "2026-01-02", D3 = "2026-01-01"}})
local K1, K2, K3 = K(e.d1), K(e.d2), K(e.d3)
local ab = e.a:and_(e.b)
local bc = e.b:and_(e.c)
local out = E:with_namespace(O)
out.identifier = e.id.key[1]
out.x = E:case{{ab, E:case{{K1:eq("one"), K2}, default = "m1"}}}
out.y = E:case{{bc, E:case{{K2:eq("one"), K3}, default = "m2"}}}
out.z = E:case{{bc, E:case{{K3:eq("one"), K1}, default = "m3"}}}
return out
