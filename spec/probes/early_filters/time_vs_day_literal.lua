-- Review O model n01_time_vs_day_literal; hand oracle in the comments below.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
local Hit, e = base("Hit", tq.Integer, {at = tq.Time, weight = tq.Integer, name = tq.String, flag = tq.Bool | nil, score = tq.Number}, {
  {ID = 1, AT = tq.value(tq.Time, "2026-01-01T10:00:00Z"), WEIGHT = 1, NAME = "a", FLAG = true, SCORE = 1.5},
  {ID = 2, AT = tq.value(tq.Time, "2026-01-01T23:30:00Z"), WEIGHT = 2, NAME = "b", FLAG = false, SCORE = 2},
  {ID = 3, AT = tq.value(tq.Time, "2026-01-01T11:30:00Z"), WEIGHT = 4, NAME = "c", SCORE = 2.5},
  {ID = 4, AT = tq.value(tq.Time, "2026-01-02T00:30:00Z"), WEIGHT = 8, NAME = "b", FLAG = true, SCORE = 3},
  {ID = 5, AT = tq.value(tq.Time, "2026-01-01T13:00:00Z"), WEIGHT = 16, NAME = "B", FLAG = false, SCORE = 2}})
local function D(v) return e.at:to_day():literal(v, tq.Day) end
local function T(v) return e.at:literal(v, tq.Time) end
-- at >= day 2026-01-02: id 4 -> [4,8,8]
O.Rows = Hit:filter(e.at:gte(D("2026-01-02")))
local out = O.Rows:with_namespace(O)
out.identifier = e.id.key[1]
out.w = e.weight:sum{by = tq.tuple{at = e.at, n = e.name}}:at(tq.tuple{at = e.at, n = e.name})
out.ws = e.weight:sum{by = e.at}:at(e.at)
return out
