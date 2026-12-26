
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
local c0 = d.ds:to_date()
local c1 = D:case{{d.ds:to_date():gt(tq.value(tq.Day, "2000-01-01")), tq.tuple(c0, 1)}}
local c2 = D:case{{d.ds:to_date():gt(tq.value(tq.Day, "2000-01-02")), tq.tuple(c1, 2)}}
local c3 = D:case{{d.ds:to_date():gt(tq.value(tq.Day, "2000-01-03")), tq.tuple(c2, 3)}}
local c4 = D:case{{d.ds:to_date():gt(tq.value(tq.Day, "2000-01-04")), tq.tuple(c3, 4)}}
local c5 = D:case{{d.ds:to_date():gt(tq.value(tq.Day, "2000-01-05")), tq.tuple(c4, 5)}}
local c6 = D:case{{d.ds:to_date():gt(tq.value(tq.Day, "2000-01-06")), tq.tuple(c5, 6)}}
local c7 = D:case{{d.ds:to_date():gt(tq.value(tq.Day, "2000-01-07")), tq.tuple(c6, 7)}}
local c8 = D:case{{d.ds:to_date():gt(tq.value(tq.Day, "2000-01-08")), tq.tuple(c7, 8)}}
local c9 = D:case{{d.ds:to_date():gt(tq.value(tq.Day, "2000-01-09")), tq.tuple(c8, 9)}}
local c10 = D:case{{d.ds:to_date():gt(tq.value(tq.Day, "2000-01-10")), tq.tuple(c9, 10)}}
local c11 = D:case{{d.ds:to_date():gt(tq.value(tq.Day, "2000-01-11")), tq.tuple(c10, 11)}}
local c12 = D:case{{d.ds:to_date():gt(tq.value(tq.Day, "2000-01-12")), tq.tuple(c11, 12)}}
local c13 = D:case{{d.ds:to_date():gt(tq.value(tq.Day, "2000-01-13")), tq.tuple(c12, 13)}}
local c14 = D:case{{d.ds:to_date():gt(tq.value(tq.Day, "2000-01-14")), tq.tuple(c13, 14)}}
local out = D:with_namespace(O)
out.identifier = d.id.key[1]
out.c = D:case{{d.ok, c14}}
return out
