local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local base = require("support")(s, dwh)
local O = tq.file_namespace("output")
local D, d = base("D", tq.Integer, {a = tq.Time | nil, b = tq.Time | nil}, {
  {ID = 1, A = tq.value(tq.Time, "2026-01-01T10:00:00Z"), B = tq.value(tq.Time, "2026-01-01T12:30:00Z")}, {ID = 2}})
local out = D:with_namespace(O)
out.id = d.id
out.dur = d.b:diff(d.a, {unit = "hour"})
out.t = tq.tuple(d.b:diff(d.a, {unit = "minute"}), d.id)
out.h = tq.tuple(tq.hours(2), d.id)
return out
