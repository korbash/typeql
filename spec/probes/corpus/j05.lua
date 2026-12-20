
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = tq.use("probe_support").build(s, dwh)
local O = tq.file_namespace("output")
local D, d = base("D", tq.Integer, {day = tq.Day | nil, at = tq.Time | nil}, {
  {ID = 1, DAY = tq.value(tq.Day, "2026-01-01"), AT = tq.value(tq.Time, "2026-01-01T10:00:00Z")},
  {ID = 2, DAY = tq.value(tq.Day, "1999-12-31"), AT = tq.value(tq.Time, "2026-06-01T23:59:59.123Z")},
  {ID = 3}})
local out = D:with_namespace(O)
out.identifier = d.id.key[1]
out.p = tq.tuple(d.day, d.at)
out.m = tq.tuple{month = d.day:to_month(), hour = d.at:to_hour(), y = d.day:to_year()}
out.mixed = d:case{{d.id.key[1]:eq(1), d.day}, default = d.id.key[1]}
out.mixed2 = d:case{{d.id.key[1]:eq(1), d.at}, default = "x"}
out.dstr = d.day:to_string()
out.tstr = d.at:to_string()
return out
