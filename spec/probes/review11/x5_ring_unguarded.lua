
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
local E, e = base("E", tq.Integer, {k = tq.Integer, d1 = tq.String | nil, d2 = tq.String | nil, d3 = tq.String | nil}, {
  {ID = 1, K = 1, D1 = "2026-01-01", D2 = "2026-01-01", D3 = "2026-01-02"},
  {ID = 2, K = 1, D1 = "2026-01-01", D2 = "2026-01-02", D3 = "bad"},
  {ID = 3, K = 2, D1 = "2026-01-02", D2 = "bad", D3 = "2026-01-01"},
  {ID = 4, K = 2, D1 = "2026-01-01", D2 = "2026-01-01", D3 = "2026-01-01"},
  {ID = 5, K = 3, D1 = "2026-01-02", D2 = "bad", D3 = "bad"},
  {ID = 6, K = 1, D1 = "2026-01-05", D2 = "bad", D3 = "bad"}})
local K1, K2, K3 = K(e.d1), K(e.d2), K(e.d3)
local out = E:with_namespace(O)
out.identifier = e.id.key[1]
out.a = K1
out.x = E:case{{e.k:eq(1), E:case{{K1:eq("one"), E:case{{K2:eq("one"), K3}, default = "p2"}}, default = "p1"}},
               {e.k:eq(2), E:case{{K3:eq("one"), E:case{{K1:eq("one"), K2}, default = "q2"}}, default = "q1"}}}
-- arithmetic lookup whose probe depends on a staged key (N(1) when K2 = one)
out.n = E:case{{e.k:eq(1):and_(K1:eq("one")), N(E:case{{K2:eq("one"), 1}, default = 2})}}
return out
