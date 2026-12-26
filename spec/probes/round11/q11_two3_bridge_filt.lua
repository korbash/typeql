
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local P, p = base("P", tq.Integer, {k = tq.Integer | nil, t = tq.Bool, v = tq.Integer, d1 = tq.String | nil, d2 = tq.String | nil, d3 = tq.String | nil, d4 = tq.String | nil, d5 = tq.String | nil, d6 = tq.String | nil}, {
  {ID = 1, K = 1, T = true, V = 10, D1 = "2026-01-01", D2 = "2026-01-02", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 2, K = 1, T = true, V = 20, D1 = "2026-01-01", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 3, K = 1, T = false, V = 30, D1 = "2026-01-01", D2 = "2026-03-03", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 4, K = 1, T = true, V = 40, D1 = "2026-01-01", D2 = "2026-01-04", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 5, K = 1, T = true, V = 50, D1 = "2026-01-02", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 6, K = 1, T = false, V = 60, D1 = "2026-02-02", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 7, K = 1, T = true, V = 70, D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 8, K = 1, T = true, V = 80, D1 = "2026-01-04", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 9, K = 2, T = false, V = 90, D1 = "bad", D2 = "2026-01-01", D3 = "2026-01-02", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 10, K = 2, T = true, V = 100, D1 = "bad", D2 = "2026-01-01", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 11, K = 2, T = true, V = 110, D1 = "bad", D2 = "2026-01-01", D3 = "2026-03-03", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 12, K = 2, T = false, V = 120, D1 = "bad", D2 = "2026-01-01", D3 = "2026-01-04", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 13, K = 2, T = true, V = 130, D1 = "bad", D2 = "2026-01-02", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 14, K = 2, T = true, V = 140, D1 = "bad", D2 = "2026-02-02", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 15, K = 2, T = false, V = 150, D1 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 16, K = 2, T = true, V = 160, D1 = "bad", D2 = "2026-01-04", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 17, K = 3, T = true, V = 170, D1 = "2026-01-02", D2 = "bad", D3 = "2026-01-01", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 18, K = 3, T = false, V = 180, D2 = "bad", D3 = "2026-01-01", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 19, K = 3, T = true, V = 190, D1 = "2026-03-03", D2 = "bad", D3 = "2026-01-01", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 20, K = 3, T = true, V = 200, D1 = "2026-01-04", D2 = "bad", D3 = "2026-01-01", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 21, K = 3, T = false, V = 210, D1 = "bad", D2 = "bad", D3 = "2026-01-02", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 22, K = 3, T = true, V = 220, D1 = "bad", D2 = "bad", D3 = "2026-02-02", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 23, K = 3, T = true, V = 230, D1 = "bad", D2 = "bad", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 24, K = 3, T = false, V = 240, D1 = "bad", D2 = "bad", D3 = "2026-01-04", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 25, K = 4, T = true, V = 250, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "2026-01-01", D5 = "2026-01-02", D6 = "bad"},
  {ID = 26, K = 4, T = true, V = 260, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "2026-01-01", D6 = "bad"},
  {ID = 27, K = 4, T = false, V = 270, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "2026-01-01", D5 = "2026-03-03", D6 = "bad"},
  {ID = 28, K = 4, T = true, V = 280, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "2026-01-01", D5 = "2026-01-04", D6 = "bad"},
  {ID = 29, K = 4, T = true, V = 290, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "2026-01-02", D5 = "bad", D6 = "bad"},
  {ID = 30, K = 4, T = false, V = 300, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "2026-02-02", D5 = "bad", D6 = "bad"},
  {ID = 31, K = 4, T = true, V = 310, D1 = "bad", D2 = "bad", D3 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 32, K = 4, T = true, V = 320, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "2026-01-04", D5 = "bad", D6 = "bad"},
  {ID = 33, K = 5, T = false, V = 330, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "2026-01-01", D6 = "2026-01-02"},
  {ID = 34, K = 5, T = true, V = 340, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "2026-01-01"},
  {ID = 35, K = 5, T = true, V = 350, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "2026-01-01", D6 = "2026-03-03"},
  {ID = 36, K = 5, T = false, V = 360, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "2026-01-01", D6 = "2026-01-04"},
  {ID = 37, K = 5, T = true, V = 370, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "2026-01-02", D6 = "bad"},
  {ID = 38, K = 5, T = true, V = 380, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "2026-02-02", D6 = "bad"},
  {ID = 39, K = 5, T = false, V = 390, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D6 = "bad"},
  {ID = 40, K = 5, T = true, V = 400, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "2026-01-04", D6 = "bad"},
  {ID = 41, K = 6, T = true, V = 410, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "2026-01-02", D5 = "bad", D6 = "2026-01-01"},
  {ID = 42, K = 6, T = false, V = 420, D1 = "bad", D2 = "bad", D3 = "bad", D5 = "bad", D6 = "2026-01-01"},
  {ID = 43, K = 6, T = true, V = 430, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "2026-03-03", D5 = "bad", D6 = "2026-01-01"},
  {ID = 44, K = 6, T = true, V = 440, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "2026-01-04", D5 = "bad", D6 = "2026-01-01"},
  {ID = 45, K = 6, T = false, V = 450, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "2026-01-02"},
  {ID = 46, K = 6, T = true, V = 460, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "2026-02-02"},
  {ID = 47, K = 6, T = true, V = 470, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad"},
  {ID = 48, K = 6, T = false, V = 480, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "2026-01-04"},
  {ID = 49, K = 7, T = true, V = 490, D1 = "bad", D2 = "bad", D3 = "2026-01-01", D4 = "2026-01-02", D5 = "bad", D6 = "bad"},
  {ID = 50, K = 7, T = true, V = 500, D1 = "bad", D2 = "bad", D3 = "2026-01-01", D5 = "bad", D6 = "bad"},
  {ID = 51, K = 7, T = false, V = 510, D1 = "bad", D2 = "bad", D3 = "2026-01-01", D4 = "2026-03-03", D5 = "bad", D6 = "bad"},
  {ID = 52, K = 7, T = true, V = 520, D1 = "bad", D2 = "bad", D3 = "2026-01-01", D4 = "2026-01-04", D5 = "bad", D6 = "bad"},
  {ID = 53, K = 7, T = true, V = 530, D1 = "bad", D2 = "bad", D3 = "2026-01-02", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 54, K = 7, T = false, V = 540, D1 = "bad", D2 = "bad", D3 = "2026-02-02", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 55, K = 7, T = true, V = 550, D1 = "bad", D2 = "bad", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 56, K = 7, T = true, V = 560, D1 = "bad", D2 = "bad", D3 = "2026-01-04", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 57, K = 8, T = false, V = 570, D1 = "2026-01-02", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "2026-01-01"},
  {ID = 58, K = 8, T = true, V = 580, D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "2026-01-01"},
  {ID = 59, K = 8, T = true, V = 590, D1 = "2026-03-03", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "2026-01-01"},
  {ID = 60, K = 8, T = false, V = 600, D1 = "2026-01-04", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "2026-01-01"},
  {ID = 61, K = 8, T = true, V = 610, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "2026-01-02"},
  {ID = 62, K = 8, T = true, V = 620, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "2026-02-02"},
  {ID = 63, K = 8, T = false, V = 630, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad"},
  {ID = 64, K = 8, T = true, V = 640, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "2026-01-04"},
  {ID = 65, T = true, V = 650, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad"},
  {ID = 66, K = 99, T = false, V = 660, D1 = "bad", D2 = "bad", D3 = "bad", D4 = "bad", D5 = "bad", D6 = "bad"}})
local Cal, cal = base("Cal", tq.Day, {name = tq.String, n = tq.String | nil}, {{ID = tq.value(tq.Day, "2026-01-01"), NAME = "jan1", N = "1"}, {ID = tq.value(tq.Day, "2026-01-02"), NAME = "jan2", N = "2"}, {ID = tq.value(tq.Day, "2026-01-03"), NAME = "jan3", N = "3"}, {ID = tq.value(tq.Day, "2026-01-04"), NAME = "jan4"}})
local O = tq.file_namespace("output")
local function cn(k) return cal.id.key[1]:inverse(k):with_namespace(s) end
local fx = P:case{{p.k:eq(1), P:case{{cn(p.d1:to_date()).name:eq("jan1"), cn(p.d2:to_date()).name}, default = "s0"}}, {p.k:eq(2), P:case{{cn(p.d2:to_date()).name:eq("jan1"), cn(p.d3:to_date()).name}, default = "s0"}}, {p.k:eq(3), P:case{{cn(p.d3:to_date()).name:eq("jan1"), cn(p.d1:to_date()).name}, default = "s0"}}, {p.k:eq(4), P:case{{cn(p.d4:to_date()).name:eq("jan1"), cn(p.d5:to_date()).name}, default = "s0"}}, {p.k:eq(5), P:case{{cn(p.d5:to_date()).name:eq("jan1"), cn(p.d6:to_date()).name}, default = "s0"}}, {p.k:eq(6), P:case{{cn(p.d6:to_date()).name:eq("jan1"), cn(p.d4:to_date()).name}, default = "s0"}}, {p.k:eq(7), P:case{{cn(p.d3:to_date()).name:eq("jan1"), cn(p.d4:to_date()).name}, default = "s0"}}, {p.k:eq(8), P:case{{cn(p.d6:to_date()).name:eq("jan1"), cn(p.d1:to_date()).name}, default = "s0"}}}:ne("s0")
s.V = P:filter(fx)
local v = s.V:with_namespace(s)
local out = s.V:with_namespace(O)
out.identifier = v.id.key[1]
out.x = s.V:case{{v.k:eq(1), s.V:case{{cn(v.d1:to_date()).name:eq("jan1"), cn(v.d2:to_date()).name}, default = "s0"}}, {v.k:eq(2), s.V:case{{cn(v.d2:to_date()).name:eq("jan1"), cn(v.d3:to_date()).name}, default = "s0"}}, {v.k:eq(3), s.V:case{{cn(v.d3:to_date()).name:eq("jan1"), cn(v.d1:to_date()).name}, default = "s0"}}, {v.k:eq(4), s.V:case{{cn(v.d4:to_date()).name:eq("jan1"), cn(v.d5:to_date()).name}, default = "s0"}}, {v.k:eq(5), s.V:case{{cn(v.d5:to_date()).name:eq("jan1"), cn(v.d6:to_date()).name}, default = "s0"}}, {v.k:eq(6), s.V:case{{cn(v.d6:to_date()).name:eq("jan1"), cn(v.d4:to_date()).name}, default = "s0"}}, {v.k:eq(7), s.V:case{{cn(v.d3:to_date()).name:eq("jan1"), cn(v.d4:to_date()).name}, default = "s0"}}, {v.k:eq(8), s.V:case{{cn(v.d6:to_date()).name:eq("jan1"), cn(v.d1:to_date()).name}, default = "s0"}}}
out.y = s.V:case{{v.k:eq(1), cn(v.d1:to_date()).name}, {v.k:eq(2), cn(v.d2:to_date()).name}, {v.k:eq(3), cn(v.d3:to_date()).name}, {v.k:eq(4), cn(v.d4:to_date()).name}, {v.k:eq(5), cn(v.d5:to_date()).name}, {v.k:eq(6), cn(v.d6:to_date()).name}, {v.k:eq(7), cn(v.d3:to_date()).name}, {v.k:eq(8), cn(v.d6:to_date()).name}}
return out
