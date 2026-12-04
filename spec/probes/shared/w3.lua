local support = tq.use("probe_support")
tq.namespace("probe_w3").build = function(s, dwh)
  local base = support.build(s, dwh)
  local W = {}
  W.G, W.g = base("G", tq.Integer, {a = tq.Integer | nil, z = tq.Integer | nil, zone = tq.String | nil, at = tq.Time | nil, ok = tq.Bool | nil, s = tq.String | nil, ds = tq.String | nil, big = tq.Integer | nil, x = tq.Number | nil, k = tq.Integer | nil}, {
    {ID = 1, A = 10, Z = 2, ZONE = "UTC", AT = tq.value(tq.Time, "2026-01-01T10:00:00Z"), OK = true, S = "12.5", DS = "2026-01-01", BIG = 3, X = 1.5, K = 1},
    {ID = 2, A = 7, Z = 0, ZONE = "Mars/Phobos", AT = tq.value(tq.Time, "2026-01-01T10:00:00Z"), OK = false, S = "abc", DS = "bad", BIG = 9223372036854775807, X = 0, K = 1},
    {ID = 3, A = -4, Z = 4, ZONE = "Europe/Moscow", AT = tq.value(tq.Time, "2026-01-02T22:30:00Z"), OK = true, S = "1e3", DS = "2025-12-31", BIG = 1000000, X = -2, K = 2},
    {ID = 4, A = 5, ZONE = "Bad/Zone", AT = tq.value(tq.Time, "2026-01-03T00:00:00Z"), OK = false, S = "", DS = "", BIG = 4611686018427387904, X = 3, K = 2},
    {ID = 5, Z = 5, ZONE = "UTC", AT = tq.value(tq.Time, "2026-01-04T23:00:00Z"), OK = true, S = "7", DS = "2026-02-28", BIG = -2, K = 3},
    {ID = 6, A = 9, Z = 3, ZONE = "Nowhere", AT = tq.value(tq.Time, "2026-01-05T01:00:00Z"), S = "x1", DS = "2026-13-01", X = 4, K = 3}})
  W.Cal, W.cal = base("Cal", tq.Day, {name = tq.String}, {
    {ID = tq.value(tq.Day, "2026-01-01"), NAME = "jan1"},
    {ID = tq.value(tq.Day, "2026-01-02"), NAME = "jan2"}})
  return W
end
