
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local P, p = base("P", tq.Integer, {k = tq.Integer | nil, t = tq.Bool, v = tq.Integer, d1 = tq.String | nil, d2 = tq.String | nil}, {
  {ID = 1, K = 1, T = true, V = 10, D1 = "2026-01-02", D2 = "bad"},
  {ID = 2, K = 1, T = true, V = 20, D2 = "bad"},
  {ID = 3, K = 1, T = false, V = 30, D1 = "2026-03-03", D2 = "bad"},
  {ID = 4, K = 1, T = true, V = 40, D1 = "2026-01-04", D2 = "bad"},
  {ID = 5, K = 2, T = true, V = 50, D1 = "bad", D2 = "2026-01-02"},
  {ID = 6, K = 2, T = false, V = 60, D1 = "bad"},
  {ID = 7, K = 2, T = true, V = 70, D1 = "bad", D2 = "2026-03-03"},
  {ID = 8, K = 2, T = true, V = 80, D1 = "bad", D2 = "2026-01-04"},
  {ID = 9, T = false, V = 90, D1 = "bad", D2 = "bad"},
  {ID = 10, K = 99, T = true, V = 100, D1 = "bad", D2 = "bad"}})
local Cal, cal = base("Cal", tq.Day, {name = tq.String, n = tq.String | nil}, {{ID = tq.value(tq.Day, "2026-01-01"), NAME = "jan1", N = "1"}, {ID = tq.value(tq.Day, "2026-01-02"), NAME = "jan2", N = "2"}, {ID = tq.value(tq.Day, "2026-01-03"), NAME = "jan3", N = "3"}, {ID = tq.value(tq.Day, "2026-01-04"), NAME = "jan4"}})
local O = tq.file_namespace("output")
local function cn(k) return cal.id.key[1]:inverse(k):with_namespace(s) end
local out = P:with_namespace(O)
out.identifier = p.id.key[1]
out.x = P:case{{p.k:eq(1), cn(p.d1:to_date()).name}, {p.k:eq(2), cn(p.d2:to_date()).name}}
return out
