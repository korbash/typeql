-- A range of instants on the image key reaches the read of the grouped rows.
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
local Hit, e = base("Hit", tq.Integer, {at = tq.Time, weight = tq.Integer}, {
  {ID = 1, AT = tq.value(tq.Time, "2026-01-01T10:00:00Z"), WEIGHT = 1},
  {ID = 2, AT = tq.value(tq.Time, "2026-01-01T10:00:00Z"), WEIGHT = 2},
  {ID = 3, AT = tq.value(tq.Time, "2026-01-01T11:30:00Z"), WEIGHT = 4},
  {ID = 4, AT = tq.value(tq.Time, "2026-01-01T12:00:00Z"), WEIGHT = 8},
  {ID = 5, AT = tq.value(tq.Time, "2026-01-01T13:00:00Z"), WEIGHT = 16}})
local moments = e.at:image{"at"}
moments.weight = e.weight:sum{by = e.at}
s.Moments = moments
local m = s.Moments:with_namespace(s)
O.Rows = s.Moments:filter(m.at:gte(m.at:literal("2026-01-01T10:30:00Z", tq.Time)):and_(m.at:lt(m.at:literal("2026-01-01T13:00:00Z", tq.Time))))
local out = O.Rows:with_namespace(O)
out.at = m.at
out.weight = m.weight
return out
