
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_w3").build(s, dwh)
local G, g = W.G, W.g
local O = tq.file_namespace("output")
local base = tq.use("probe_support").build(s, dwh)
local D, d = base("D", tq.Integer, {ds = tq.String | nil, ok = tq.Bool | nil, k = tq.Integer | nil, zone = tq.String | nil, at = tq.Time | nil}, {
  {ID = 1, DS = "2026-01-01", OK = true, K = 1, ZONE = "UTC", AT = tq.value(tq.Time, "2026-01-01T10:00:00Z")},
  {ID = 2, DS = "2026-01-02", OK = false, K = 1, ZONE = "UTC", AT = tq.value(tq.Time, "2026-01-02T10:00:00Z")},
  {ID = 3, DS = "2026-01-03", OK = true, K = 2, ZONE = "UTC", AT = tq.value(tq.Time, "2026-01-02T10:00:00Z")},
  {ID = 5, DS = "2026-01-05", OK = true, K = 2, ZONE = "UTC", AT = tq.value(tq.Time, "2026-01-05T10:00:00Z")},
  {ID = 4, OK = true, K = 3}})
local Cal, cal = W.Cal, W.cal
local h0 = d.ds:to_date()
local h1 = d.ds:to_date():gt(tq.value(tq.Day, "2000-01-01")):choose(tq.tuple(h0, 1), nil)
local h2 = d.ds:to_date():gt(tq.value(tq.Day, "2000-01-02")):choose(tq.tuple(h1, 2), nil)
local h3 = d.ds:to_date():gt(tq.value(tq.Day, "2000-01-03")):choose(tq.tuple(h2, 3), nil)
local h4 = d.ds:to_date():gt(tq.value(tq.Day, "2000-01-04")):choose(tq.tuple(h3, 4), nil)
local h5 = d.ds:to_date():gt(tq.value(tq.Day, "2000-01-05")):choose(tq.tuple(h4, 5), nil)
local h6 = d.ds:to_date():gt(tq.value(tq.Day, "2000-01-06")):choose(tq.tuple(h5, 6), nil)
local h7 = d.ds:to_date():gt(tq.value(tq.Day, "2000-01-07")):choose(tq.tuple(h6, 7), nil)
local h8 = d.ds:to_date():gt(tq.value(tq.Day, "2000-01-08")):choose(tq.tuple(h7, 8), nil)
local h9 = d.ds:to_date():gt(tq.value(tq.Day, "2000-01-09")):choose(tq.tuple(h8, 9), nil)
local h10 = d.ds:to_date():gt(tq.value(tq.Day, "2000-01-10")):choose(tq.tuple(h9, 10), nil)
local h11 = d.ds:to_date():gt(tq.value(tq.Day, "2000-01-11")):choose(tq.tuple(h10, 11), nil)
local h12 = d.ds:to_date():gt(tq.value(tq.Day, "2000-01-12")):choose(tq.tuple(h11, 12), nil)
local h13 = d.ds:to_date():gt(tq.value(tq.Day, "2000-01-13")):choose(tq.tuple(h12, 13), nil)
local h14 = d.ds:to_date():gt(tq.value(tq.Day, "2000-01-14")):choose(tq.tuple(h13, 14), nil)
local out = D:with_namespace(O)
out.identifier = d.id.key[1]
out.c = d.ok:choose(h14, nil)
return out
