
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local P, p = base("P", tq.Integer, {k = tq.Integer | nil, t = tq.Bool, v = tq.Integer, d1 = tq.String | nil, d2 = tq.String | nil, d3 = tq.String | nil, d4 = tq.String | nil, d5 = tq.String | nil, d6 = tq.String | nil, d7 = tq.String | nil}, {
  {ID = 1, K = 1, T = true, V = 10, D1 = "2026-01-01", D2 = "2026-01-01", D3 = "2026-01-01", D4 = "2026-01-01", D5 = "2026-01-01", D6 = "2026-01-01", D7 = "2026-01-02"},
  {ID = 2, K = 1, T = true, V = 20, D1 = "2026-01-01", D2 = "2026-01-01", D3 = "2026-01-01", D4 = "2026-01-01", D5 = "2026-01-01", D6 = "2026-01-01"},
  {ID = 3, K = 1, T = false, V = 30, D1 = "2026-01-01", D2 = "2026-01-01", D3 = "2026-01-01", D4 = "2026-01-01", D5 = "2026-01-01", D6 = "2026-01-01", D7 = "2026-03-03"},
  {ID = 4, K = 1, T = true, V = 40, D1 = "2026-01-01", D2 = "2026-01-01", D3 = "2026-01-01", D4 = "2026-01-01", D5 = "2026-01-01", D6 = "2026-01-01", D7 = "2026-01-04"},
  {ID = 5, K = 1, T = true, V = 50, D1 = "2026-01-02", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad", D7 = "bad"},
  {ID = 6, K = 1, T = false, V = 60, D1 = "2026-02-02", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad", D7 = "bad"},
  {ID = 7, K = 1, T = true, V = 70, D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad", D7 = "bad"},
  {ID = 8, K = 1, T = true, V = 80, D1 = "2026-01-04", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad", D7 = "bad"},
  {ID = 9, K = 1, T = false, V = 90, D1 = "2026-01-01", D2 = "2026-01-02", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad", D7 = "bad"},
  {ID = 10, K = 1, T = true, V = 100, D1 = "2026-01-01", D2 = "2026-02-02", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad", D7 = "bad"},
  {ID = 11, K = 1, T = true, V = 110, D1 = "2026-01-01", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad", D7 = "bad"},
  {ID = 12, K = 1, T = false, V = 120, D1 = "2026-01-01", D2 = "2026-01-04", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad", D7 = "bad"},
  {ID = 13, K = 1, T = true, V = 130, D1 = "2026-01-01", D2 = "2026-01-01", D3 = "2026-01-02", D4 = "bad", D5 = "bad", D6 = "bad", D7 = "bad"},
  {ID = 14, K = 1, T = true, V = 140, D1 = "2026-01-01", D2 = "2026-01-01", D3 = "2026-02-02", D4 = "bad", D5 = "bad", D6 = "bad", D7 = "bad"},
  {ID = 15, K = 1, T = false, V = 150, D1 = "2026-01-01", D2 = "2026-01-01", D4 = "bad", D5 = "bad", D6 = "bad", D7 = "bad"},
  {ID = 16, K = 1, T = true, V = 160, D1 = "2026-01-01", D2 = "2026-01-01", D3 = "2026-01-04", D4 = "bad", D5 = "bad", D6 = "bad", D7 = "bad"},
  {ID = 17, K = 1, T = true, V = 170, D1 = "2026-01-01", D2 = "2026-01-01", D3 = "2026-01-01", D4 = "2026-01-02", D5 = "bad", D6 = "bad", D7 = "bad"},
  {ID = 18, K = 1, T = false, V = 180, D1 = "2026-01-01", D2 = "2026-01-01", D3 = "2026-01-01", D4 = "2026-02-02", D5 = "bad", D6 = "bad", D7 = "bad"},
  {ID = 19, K = 1, T = true, V = 190, D1 = "2026-01-01", D2 = "2026-01-01", D3 = "2026-01-01", D5 = "bad", D6 = "bad", D7 = "bad"},
  {ID = 20, K = 1, T = true, V = 200, D1 = "2026-01-01", D2 = "2026-01-01", D3 = "2026-01-01", D4 = "2026-01-04", D5 = "bad", D6 = "bad", D7 = "bad"},
  {ID = 21, K = 1, T = false, V = 210, D1 = "2026-01-01", D2 = "2026-01-01", D3 = "2026-01-01", D4 = "2026-01-01", D5 = "2026-01-02", D6 = "bad", D7 = "bad"},
  {ID = 22, K = 1, T = true, V = 220, D1 = "2026-01-01", D2 = "2026-01-01", D3 = "2026-01-01", D4 = "2026-01-01", D5 = "2026-02-02", D6 = "bad", D7 = "bad"},
  {ID = 23, K = 1, T = true, V = 230, D1 = "2026-01-01", D2 = "2026-01-01", D3 = "2026-01-01", D4 = "2026-01-01", D6 = "bad", D7 = "bad"},
  {ID = 24, K = 1, T = false, V = 240, D1 = "2026-01-01", D2 = "2026-01-01", D3 = "2026-01-01", D4 = "2026-01-01", D5 = "2026-01-04", D6 = "bad", D7 = "bad"},
  {ID = 25, K = 1, T = true, V = 250, D1 = "2026-01-01", D2 = "2026-01-01", D3 = "2026-01-01", D4 = "2026-01-01", D5 = "2026-01-01", D6 = "2026-01-02", D7 = "bad"},
  {ID = 26, K = 1, T = true, V = 260, D1 = "2026-01-01", D2 = "2026-01-01", D3 = "2026-01-01", D4 = "2026-01-01", D5 = "2026-01-01", D6 = "2026-02-02", D7 = "bad"},
  {ID = 27, K = 1, T = false, V = 270, D1 = "2026-01-01", D2 = "2026-01-01", D3 = "2026-01-01", D4 = "2026-01-01", D5 = "2026-01-01", D7 = "bad"},
  {ID = 28, K = 1, T = true, V = 280, D1 = "2026-01-01", D2 = "2026-01-01", D3 = "2026-01-01", D4 = "2026-01-01", D5 = "2026-01-01", D6 = "2026-01-04", D7 = "bad"},
  {ID = 29, T = true, V = 290, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad", D7 = "bad"},
  {ID = 30, K = 99, T = false, V = 300, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad", D7 = "bad"}})
local Cal, cal = base("Cal", tq.Day, {name = tq.String, n = tq.String | nil}, {{ID = tq.value(tq.Day, "2026-01-01"), NAME = "jan1", N = "1"}, {ID = tq.value(tq.Day, "2026-01-02"), NAME = "jan2", N = "2"}, {ID = tq.value(tq.Day, "2026-01-03"), NAME = "jan3", N = "3"}, {ID = tq.value(tq.Day, "2026-01-04"), NAME = "jan4"}})
local O = tq.file_namespace("output")
local function cn(k) return cal.id.key[1]:inverse(k):with_namespace(s) end
s.V1 = P:filter(P:case{{p.k:eq(1), cn(p.d1:to_date()).name}}:eq("jan1"))
local v1 = s.V1:with_namespace(s)
s.V2 = s.V1:filter(cn(v1.d2:to_date()).name:eq("jan1"))
local v2 = s.V2:with_namespace(s)
s.V3 = s.V2:filter(cn(v2.d3:to_date()).name:eq("jan1"))
local v3 = s.V3:with_namespace(s)
s.V4 = s.V3:filter(cn(v3.d4:to_date()).name:eq("jan1"))
local v4 = s.V4:with_namespace(s)
s.V5 = s.V4:filter(cn(v4.d5:to_date()).name:eq("jan1"))
local v5 = s.V5:with_namespace(s)
s.V6 = s.V5:filter(cn(v5.d6:to_date()).name:eq("jan1"))
local v6 = s.V6:with_namespace(s)
local out = s.V6:with_namespace(O)
out.identifier = v6.id.key[1]
out.y0 = cn(v6.d1:to_date()).name
out.y1 = cn(v6.d2:to_date()).name
out.y2 = cn(v6.d3:to_date()).name
out.y3 = cn(v6.d4:to_date()).name
out.y4 = cn(v6.d5:to_date()).name
out.y5 = cn(v6.d6:to_date()).name
out.y6 = cn(v6.d7:to_date()).name
return out
