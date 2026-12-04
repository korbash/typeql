local support = tq.use("probe_support")
tq.namespace("probe_w9").build = function(s, dwh)
  local base = support.build(s, dwh)
  local W = {}
  local function T(x) return tq.value(tq.Time, x) end
  W.P, W.p = base("P", tq.Integer, {ds = tq.String | nil, ok = tq.Bool | nil, c = tq.Integer | nil, ns = tq.String | nil, d = tq.Integer | nil, v = tq.Integer | nil, zone = tq.String | nil, at = tq.Time | nil}, {
    {ID = 1, DS = "2026-01-01", OK = true,  C = 1, NS = "1",  D = 1, V = 10, ZONE = "UTC", AT = T("2026-01-01T10:00:00Z")},
    {ID = 2, DS = "2026-01-02", OK = false, C = 1, NS = "2",  D = 0, V = 20, ZONE = "Bad/Zone", AT = T("2026-01-02T10:00:00Z")},
    {ID = 3, DS = "2026-01-02", OK = true,  C = 2, NS = "2",  D = 2, V = 20, ZONE = "UTC", AT = T("2026-01-02T10:00:00Z")},
    {ID = 4, DS = "",                       C = 2, NS = "5",           V = 5,  ZONE = "UTC", AT = T("2026-01-03T10:00:00Z")},
    {ID = 5, DS = "2026-01-05", OK = true,  C = 3, NS = "10", D = 5, V = 50, ZONE = "UTC", AT = T("2026-01-05T10:00:00Z")},
    {ID = 6,                    OK = true,            NS = "1",  D = 0, V = 7},
    {ID = 7, DS = "2026-13-01", OK = false, C = 3, NS = "1e", D = 3, V = 9, ZONE = "UTC", AT = T("2026-01-02T10:00:00Z")},
    {ID = 8, DS = "2026-01-03", OK = false, C = 1, NS = "zz", D = 1, V = 10, ZONE = "Bad/Zone", AT = T("2026-01-03T10:00:00Z")}})
  W.Cal, W.cal = base("Cal", tq.Day, {name = tq.String, n = tq.String | nil}, {
    {ID = tq.value(tq.Day, "2026-01-01"), NAME = "jan1", N = "1"},
    {ID = tq.value(tq.Day, "2026-01-02"), NAME = "jan2", N = "x"},
    {ID = tq.value(tq.Day, "2026-01-03"), NAME = "jan3", N = "10"}})
  W.Num, W.num = base("Num", tq.Number, {name = tq.String, ds = tq.String | nil}, {
    {ID = 1, NAME = "one", DS = "2026-01-02"}, {ID = 2, NAME = "two", DS = "nope"}, {ID = 10, NAME = "ten", DS = "2026-01-03"}, {ID = 5, NAME = "five"}})
  return W
end
