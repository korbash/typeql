local support = tq.use("probe_support")
tq.namespace("probe_w4").build = function(s, dwh)
  local base = support.build(s, dwh)
  local W = {}
  W.N, W.n = base("N", tq.Integer, {i = tq.Integer | nil, x = tq.Number | nil, s = tq.String | nil}, {
    {ID = 1, I = 1, X = 0.1, S = "1"},
    {ID = 2, I = 2, X = 0.2, S = "a"},
    {ID = 3, I = 3, X = 0.3, S = "1"},
    {ID = 4, I = 9007199254740993, X = 1e-7, S = "0.1"},
    {ID = 5, I = -1, X = 1e20, S = "1.0"},
    {ID = 6, I = 0, X = 0.30000000000000004, S = "x"},
    {ID = 7, I = 4, X = 2.5},
    {ID = 8, S = "2"}})
  W.Mm, W.mm = base("Mm", tq.Number, {name = tq.String}, {
    {ID = 0.5, NAME = "half"}, {ID = 1, NAME = "one"}, {ID = 1.5, NAME = "onehalf"},
    {ID = 0.1, NAME = "tenth"}, {ID = 2.5, NAME = "twohalf"}})
  return W
end
