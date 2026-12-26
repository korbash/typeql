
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
s.V1 = D:filter(d.ok)
local v1 = s.V1:with_namespace(s)
s.V2 = s.V1:filter(v1.ds:to_date():gt(tq.value(tq.Day, "2000-01-01")))
local v2 = s.V2:with_namespace(s)
s.V3 = s.V2:filter(v2.ds:to_date():gt(tq.value(tq.Day, "2000-01-02")))
local v3 = s.V3:with_namespace(s)
s.V4 = s.V3:filter(v3.ds:to_date():gt(tq.value(tq.Day, "2000-01-03")))
local v4 = s.V4:with_namespace(s)
s.V5 = s.V4:filter(v4.ds:to_date():gt(tq.value(tq.Day, "2000-01-04")))
local v5 = s.V5:with_namespace(s)
s.V6 = s.V5:filter(v5.ds:to_date():gt(tq.value(tq.Day, "2000-01-05")))
local v6 = s.V6:with_namespace(s)
s.V7 = s.V6:filter(v6.ds:to_date():gt(tq.value(tq.Day, "2000-01-06")))
local v7 = s.V7:with_namespace(s)
s.V8 = s.V7:filter(v7.ds:to_date():gt(tq.value(tq.Day, "2000-01-07")))
local v8 = s.V8:with_namespace(s)
s.V9 = s.V8:filter(v8.ds:to_date():gt(tq.value(tq.Day, "2000-01-08")))
local v9 = s.V9:with_namespace(s)
s.V10 = s.V9:filter(v9.ds:to_date():gt(tq.value(tq.Day, "2000-01-09")))
local v10 = s.V10:with_namespace(s)
s.V11 = s.V10:filter(v10.ds:to_date():gt(tq.value(tq.Day, "2000-01-10")))
local v11 = s.V11:with_namespace(s)
s.V12 = s.V11:filter(v11.ds:to_date():gt(tq.value(tq.Day, "2000-01-11")))
local v12 = s.V12:with_namespace(s)
local out = s.V12:with_namespace(O)
out.identifier = v12.id.key[1]
out.c00 = tq.tuple(v12.ds:to_date(), 0)
out.c01 = tq.tuple(v12.ds:to_date(), 1)
out.c02 = tq.tuple(v12.ds:to_date(), 2)
out.c03 = tq.tuple(v12.ds:to_date(), 3)
out.c04 = tq.tuple(v12.ds:to_date(), 4)
out.c05 = tq.tuple(v12.ds:to_date(), 5)
out.c06 = tq.tuple(v12.ds:to_date(), 6)
out.c07 = tq.tuple(v12.ds:to_date(), 7)
out.c08 = tq.tuple(v12.ds:to_date(), 8)
out.c09 = tq.tuple(v12.ds:to_date(), 9)
return out
