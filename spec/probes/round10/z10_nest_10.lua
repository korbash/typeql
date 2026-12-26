
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local P, p = base("P", tq.Integer, {k = tq.Integer | nil, t = tq.Bool, v = tq.Integer, d1 = tq.String | nil, d2 = tq.String | nil}, {
  {ID = 1, K = 1, T = true, V = 10, D1 = "2026-01-01", D2 = "2026-01-02"},
  {ID = 2, K = 1, T = true, V = 20, D1 = "2026-01-01"},
  {ID = 3, K = 1, T = false, V = 30, D1 = "2026-01-01", D2 = "2026-03-03"},
  {ID = 4, K = 1, T = true, V = 40, D1 = "2026-01-01", D2 = "2026-01-04"},
  {ID = 5, K = 1, T = true, V = 50, D1 = "2026-01-02", D2 = "bad"},
  {ID = 6, K = 1, T = false, V = 60, D1 = "2026-02-02", D2 = "bad"},
  {ID = 7, K = 1, T = true, V = 70, D2 = "bad"},
  {ID = 8, K = 1, T = true, V = 80, D1 = "2026-01-04", D2 = "bad"},
  {ID = 9, K = 2, T = false, V = 90, D1 = "2026-01-02", D2 = "2026-01-01"},
  {ID = 10, K = 2, T = true, V = 100, D2 = "2026-01-01"},
  {ID = 11, K = 2, T = true, V = 110, D1 = "2026-03-03", D2 = "2026-01-01"},
  {ID = 12, K = 2, T = false, V = 120, D1 = "2026-01-04", D2 = "2026-01-01"},
  {ID = 13, K = 2, T = true, V = 130, D1 = "bad", D2 = "2026-01-02"},
  {ID = 14, K = 2, T = true, V = 140, D1 = "bad", D2 = "2026-02-02"},
  {ID = 15, K = 2, T = false, V = 150, D1 = "bad"},
  {ID = 16, K = 2, T = true, V = 160, D1 = "bad", D2 = "2026-01-04"},
  {ID = 17, T = true, V = 170, D1 = "bad", D2 = "bad"},
  {ID = 18, K = 99, T = false, V = 180, D1 = "bad", D2 = "bad"}})
local Cal, cal = base("Cal", tq.Day, {name = tq.String, n = tq.String | nil}, {{ID = tq.value(tq.Day, "2026-01-01"), NAME = "jan1", N = "1"}, {ID = tq.value(tq.Day, "2026-01-02"), NAME = "jan2", N = "2"}, {ID = tq.value(tq.Day, "2026-01-03"), NAME = "jan3", N = "3"}, {ID = tq.value(tq.Day, "2026-01-04"), NAME = "jan4"}})
local O = tq.file_namespace("output")
local function cn(k) return cal.id.key[1]:inverse(k):with_namespace(s) end
local x0 = P:case{{p.k:eq(1), P:case{{cn(p.d1:to_date()).name:eq("jan1"), cn(p.d2:to_date()).name}, default = "s0"}}, {p.k:eq(2), P:case{{cn(p.d2:to_date()).name:eq("jan1"), cn(p.d1:to_date()).name}, default = "s0"}}}
local x1 = P:case{{p.k:eq(1), x0:upper()}, {p.k:eq(2), P:case{{cn(p.d2:to_date()).name:eq("jan1"), cn(p.d1:to_date()).name}, default = x0}}, default = P:case{{x0:eq("JAN2"), x0:lower()}, default = x0}}
local x2 = P:case{{p.k:eq(1), x1:upper()}, {p.k:eq(2), P:case{{cn(p.d2:to_date()).name:eq("jan1"), cn(p.d1:to_date()).name}, default = x1}}, default = P:case{{x1:eq("JAN2"), x1:lower()}, default = x1}}
local x3 = P:case{{p.k:eq(1), x2:upper()}, {p.k:eq(2), P:case{{cn(p.d2:to_date()).name:eq("jan1"), cn(p.d1:to_date()).name}, default = x2}}, default = P:case{{x2:eq("JAN2"), x2:lower()}, default = x2}}
local x4 = P:case{{p.k:eq(1), x3:upper()}, {p.k:eq(2), P:case{{cn(p.d2:to_date()).name:eq("jan1"), cn(p.d1:to_date()).name}, default = x3}}, default = P:case{{x3:eq("JAN2"), x3:lower()}, default = x3}}
local x5 = P:case{{p.k:eq(1), x4:upper()}, {p.k:eq(2), P:case{{cn(p.d2:to_date()).name:eq("jan1"), cn(p.d1:to_date()).name}, default = x4}}, default = P:case{{x4:eq("JAN2"), x4:lower()}, default = x4}}
local x6 = P:case{{p.k:eq(1), x5:upper()}, {p.k:eq(2), P:case{{cn(p.d2:to_date()).name:eq("jan1"), cn(p.d1:to_date()).name}, default = x5}}, default = P:case{{x5:eq("JAN2"), x5:lower()}, default = x5}}
local x7 = P:case{{p.k:eq(1), x6:upper()}, {p.k:eq(2), P:case{{cn(p.d2:to_date()).name:eq("jan1"), cn(p.d1:to_date()).name}, default = x6}}, default = P:case{{x6:eq("JAN2"), x6:lower()}, default = x6}}
local x8 = P:case{{p.k:eq(1), x7:upper()}, {p.k:eq(2), P:case{{cn(p.d2:to_date()).name:eq("jan1"), cn(p.d1:to_date()).name}, default = x7}}, default = P:case{{x7:eq("JAN2"), x7:lower()}, default = x7}}
local x9 = P:case{{p.k:eq(1), x8:upper()}, {p.k:eq(2), P:case{{cn(p.d2:to_date()).name:eq("jan1"), cn(p.d1:to_date()).name}, default = x8}}, default = P:case{{x8:eq("JAN2"), x8:lower()}, default = x8}}
local x10 = P:case{{p.k:eq(1), x9:upper()}, {p.k:eq(2), P:case{{cn(p.d2:to_date()).name:eq("jan1"), cn(p.d1:to_date()).name}, default = x9}}, default = P:case{{x9:eq("JAN2"), x9:lower()}, default = x9}}
local out = P:with_namespace(O)
out.identifier = p.id.key[1]
out.x = x10
return out
