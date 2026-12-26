
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local P, p = base("P", tq.Integer, {k = tq.Integer | nil, t = tq.Bool, v = tq.Integer, d1 = tq.String | nil, d2 = tq.String | nil, d3 = tq.String | nil, d4 = tq.String | nil, d5 = tq.String | nil, d6 = tq.String | nil}, {
  {ID = 1, K = 1, T = true, V = 10, D1 = "2026-01-01", D2 = "2026-01-01", D3 = "2026-01-01", D4 = "2026-01-01", D5 = "2026-01-01", D6 = "2026-01-01"},
  {ID = 2, K = 1, T = false, V = 20, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 3, K = 1, T = true, V = 30, D1 = "2026-01-01", D2 = "2026-01-02", D3 = "2026-01-02", D4 = "2026-01-01", D5 = "2026-01-01", D6 = "2026-01-02"},
  {ID = 4, K = 1, T = false, V = 40, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 5, K = 1, T = true, V = 50, D1 = "2026-01-01", D4 = "2026-01-01", D5 = "2026-01-01"},
  {ID = 6, K = 1, T = false, V = 60, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 7, K = 1, T = true, V = 70, D1 = "2026-01-01", D2 = "2026-03-03", D3 = "2026-03-03", D4 = "2026-01-01", D5 = "2026-01-01", D6 = "2026-03-03"},
  {ID = 8, K = 1, T = false, V = 80, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 9, K = 1, T = true, V = 90, D1 = "2026-01-02", D2 = "2026-01-01", D3 = "2026-01-01", D4 = "2026-01-02", D5 = "2026-01-02", D6 = "2026-01-01"},
  {ID = 10, K = 1, T = false, V = 100, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 11, K = 1, T = true, V = 110, D1 = "2026-01-02", D2 = "2026-01-02", D3 = "2026-01-02", D4 = "2026-01-02", D5 = "2026-01-02", D6 = "2026-01-02"},
  {ID = 12, K = 1, T = false, V = 120, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 13, K = 1, T = true, V = 130, D1 = "2026-01-02", D4 = "2026-01-02", D5 = "2026-01-02"},
  {ID = 14, K = 1, T = false, V = 140, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 15, K = 1, T = true, V = 150, D1 = "2026-01-02", D2 = "2026-03-03", D3 = "2026-03-03", D4 = "2026-01-02", D5 = "2026-01-02", D6 = "2026-03-03"},
  {ID = 16, K = 1, T = false, V = 160, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 17, K = 1, T = true, V = 170, D2 = "2026-01-01", D3 = "2026-01-01", D6 = "2026-01-01"},
  {ID = 18, K = 1, T = false, V = 180, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 19, K = 1, T = true, V = 190, D2 = "2026-01-02", D3 = "2026-01-02", D6 = "2026-01-02"},
  {ID = 20, K = 1, T = false, V = 200, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 21, K = 1, T = true, V = 210},
  {ID = 22, K = 1, T = false, V = 220, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 23, K = 1, T = true, V = 230, D2 = "2026-03-03", D3 = "2026-03-03", D6 = "2026-03-03"},
  {ID = 24, K = 1, T = false, V = 240, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 25, K = 1, T = true, V = 250, D1 = "2026-03-03", D2 = "2026-01-01", D3 = "2026-01-01", D4 = "2026-03-03", D5 = "2026-03-03", D6 = "2026-01-01"},
  {ID = 26, K = 1, T = false, V = 260, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 27, K = 1, T = true, V = 270, D1 = "2026-03-03", D2 = "2026-01-02", D3 = "2026-01-02", D4 = "2026-03-03", D5 = "2026-03-03", D6 = "2026-01-02"},
  {ID = 28, K = 1, T = false, V = 280, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 29, K = 1, T = true, V = 290, D1 = "2026-03-03", D4 = "2026-03-03", D5 = "2026-03-03"},
  {ID = 30, K = 1, T = false, V = 300, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 31, K = 1, T = true, V = 310, D1 = "2026-03-03", D2 = "2026-03-03", D3 = "2026-03-03", D4 = "2026-03-03", D5 = "2026-03-03", D6 = "2026-03-03"},
  {ID = 32, K = 1, T = false, V = 320, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad"}})
local Cal, cal = base("Cal", tq.Day, {name = tq.String, n = tq.String | nil}, {{ID = tq.value(tq.Day, "2026-01-01"), NAME = "jan1", N = "1"}, {ID = tq.value(tq.Day, "2026-01-02"), NAME = "jan2", N = "2"}, {ID = tq.value(tq.Day, "2026-01-03"), NAME = "jan3", N = "3"}, {ID = tq.value(tq.Day, "2026-01-04"), NAME = "jan4"}})
local O = tq.file_namespace("output")
local function cn(k) return cal.id.key[1]:inverse(k):with_namespace(s) end
local fx = P:case{{p.t, cn(p.d1:to_date()).name}}:eq("jan1"):or_(P:case{{p.t, cn(p.d2:to_date()).name}}:eq("jan1")):or_(P:case{{p.t, cn(p.d3:to_date()).name}}:eq("jan1")):or_(P:case{{p.t, cn(p.d4:to_date()).name}}:eq("jan1")):or_(P:case{{p.t, cn(p.d5:to_date()).name}}:eq("jan1")):or_(P:case{{p.t, cn(p.d6:to_date()).name}}:eq("jan1"))
s.V = P:filter(fx)
local v = s.V:with_namespace(s)
local out = s.V:with_namespace(O)
out.identifier = v.id.key[1]
out.y0 = s.V:case{{cn(v.d1:to_date()).name:eq("jan1"), cn(v.d2:to_date()).n}, default = cn(v.d1:to_date()).name}
out.y1 = s.V:case{{cn(v.d2:to_date()).name:eq("jan1"), cn(v.d3:to_date()).n}, default = cn(v.d2:to_date()).name}
out.y2 = s.V:case{{cn(v.d3:to_date()).name:eq("jan1"), cn(v.d4:to_date()).n}, default = cn(v.d3:to_date()).name}
out.y3 = s.V:case{{cn(v.d4:to_date()).name:eq("jan1"), cn(v.d5:to_date()).n}, default = cn(v.d4:to_date()).name}
out.y4 = s.V:case{{cn(v.d5:to_date()).name:eq("jan1"), cn(v.d6:to_date()).n}, default = cn(v.d5:to_date()).name}
out.y5 = s.V:case{{cn(v.d6:to_date()).name:eq("jan1"), cn(v.d1:to_date()).n}, default = cn(v.d6:to_date()).name}
return out
