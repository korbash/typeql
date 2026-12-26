local support = tq.use("probe_support")
tq.namespace("rr_support").build = function(s, dwh)
  local base = support.build(s, dwh)
  local Sale, e = base("Sale", tq.Integer, {
    a = tq.Integer | nil, b = tq.Integer | nil, s = tq.String | nil, f = tq.Bool | nil,
    n = tq.Integer, txt = tq.String | nil, rk = tq.Integer | nil}, {
    {ID = 1, A = 10, B = 2, S = "Ab", F = true, N = 0, TXT = "5", RK = 1},
    {ID = 2, A = 7, B = 0, S = "ÄB", F = false, N = 1, TXT = "x", RK = 9},
    {ID = 3, B = 3, N = 2, RK = nil},
    {ID = 4, A = 4, S = "ab", F = true, N = 0, TXT = "12", RK = 2},
    {ID = 5, A = 0, B = 5, S = "", F = false, N = 3, TXT = "", RK = 1},
    {ID = 6, A = -3, B = -1, S = "aB ", N = 1, TXT = "7", RK = 3}})
  local Ref, r = base("Ref", tq.Integer, {v = tq.Integer, w = tq.Bool, nm = tq.String}, {
    {ID = 1, V = 100, W = true, NM = "one"}, {ID = 2, V = 200, W = false, NM = "two"},
    {ID = 3, V = 300, W = true, NM = "three"}, {ID = 4, V = 400, W = false, NM = "four"}})
  local ref = r.id.key[1]:inverse(e.rk):with_namespace(s)
  return {Sale = Sale, e = e, Ref = Ref, r = r, ref = ref}
end
