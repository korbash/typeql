local support = tq.use("probe_support")
tq.namespace("probe_w2").build = function(s, dwh)
  local base = support.build(s, dwh)
  local W = {}
  W.T, W.t = base("T", tq.Integer, {s = tq.String | nil, n = tq.Integer | nil, x = tq.Number | nil, b = tq.Bool | nil, g = tq.String | nil, ds = tq.String | nil, ok = tq.Bool | nil, big = tq.Integer | nil}, {
    {ID = 1, S = "true", N = 0, X = 1.5, B = true, G = "a", DS = "2026-01-01", OK = true, BIG = 9223372036854775807},
    {ID = 2, S = "abc", N = 2, X = -0.25, B = false, G = "a", DS = "bad", OK = false, BIG = 2},
    {ID = 3, S = "12.5", N = -1, X = 1e20, G = "b", DS = "2025-12-31", OK = true, BIG = -5},
    {ID = 4, S = "", N = 3, X = 0, B = true, G = "b", DS = "", OK = false},
    {ID = 5, N = 1, X = 123456789.125, B = false, BIG = 0},
    {ID = 6, S = "false", G = "c", DS = "2026-02-30", OK = false, BIG = 7}})
  return W
end
