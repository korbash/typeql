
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
local E, e = base("E", tq.Integer, {g = tq.Integer | nil, d1 = tq.String | nil, d2 = tq.String | nil}, {
  {ID = 1, G = 1, D1 = "2026-01-01", D2 = "2026-01-02"},
  {ID = 2, G = 2, D1 = "2026-01-02", D2 = "2026-01-01"},
  {ID = 3, D1 = "bad", D2 = "bad"},
  {ID = 4, G = 3, D1 = "bad", D2 = "bad"},
  {ID = 5, G = 1, D1 = "2026-01-02", D2 = "bad"},
  {ID = 6, G = 2, D1 = "bad", D2 = "2026-01-02"}})
local K1, K2 = K(e.d1), K(e.d2)
local out = E:with_namespace(O)
out.identifier = e.id.key[1]
out.x = E:case{{e.g:eq(1), E:case{{K1:eq("one"), K2}, default = "a"}}, {e.g:eq(2), E:case{{K2:eq("one"), K1}, default = "b"}}}
out.y = E:case{{e.g:ne(1):and_(e.g:ne(2)), "other"}, {e.g:eq(1), K1}, {e.g:eq(2), K2}}
return out
