
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local base = tq.use("probe_support").build(s, dwh)
local Q, q = base("Q", tq.Integer, {v = tq.String | nil, n = tq.Integer | nil, x = tq.Number | nil, f = tq.Bool | nil, d = tq.Day | nil, zone = tq.String | nil, at = tq.Time | nil, ok = tq.Bool | nil}, {
  {ID = 1, V = 'q"uote', N = 9007199254740993, X = 1e-7, F = true, D = tq.value(tq.Day, "2026-01-01"), ZONE = "UTC", AT = tq.value(tq.Time, "2026-03-01T05:00:00Z"), OK = true},
  {ID = 2, V = "back\\slash", N = -9007199254740993, X = -1e20, F = false, ZONE = "Bad/Zone", AT = tq.value(tq.Time, "2026-03-01T05:00:00Z"), OK = false},
  {ID = 3, V = "uni é 😀", N = 0, X = 123456789.125, D = tq.value(tq.Day, "2024-02-29"), ZONE = "UTC", AT = tq.value(tq.Time, "2024-02-29T23:59:59Z"), OK = true},
  {ID = 4, X = 0.1, F = true, OK = true},
  {ID = 5, V = "", N = -1, X = 1e300, ZONE = "Mars/Phobos", AT = tq.value(tq.Time, "2026-01-01T00:00:00Z")},
  {ID = 6, V = "a\\\"b'c", N = 42, X = -0.25, F = false, D = tq.value(tq.Day, "2026-12-31"), ZONE = "UTC", AT = tq.value(tq.Time, "2026-12-31T23:00:00Z"), OK = true}})
local base2 = tq.use("probe_support").build(s, dwh)
local L, l = base2("L", tq.String, {title = tq.String | nil}, {
  {ID = 'q"uote', TITLE = 'T"1'}, {ID = "uni é 😀", TITLE = "t\\2"}, {ID = "", TITLE = "empty"}, {ID = "a\\\"b'c", TITLE = "t4"}})
local r = l.id.key[1]:inverse(Q:case{{q.ok, q.v}}):with_namespace(s).title
local out = Q:with_namespace(O)
out.identifier = q.id.key[1]
out.r = r
out.j = tq.tuple(r, q.id.key[1])
out.k = Q:case{{q.ok, tq.tuple{r = r, t = q.at:to_timezone(q.zone):to_day()}}}
return out
