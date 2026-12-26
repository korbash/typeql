
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

local base = tq.use("probe_support").build(s, dwh)
local E, e = base("E", tq.Integer, {at = tq.Time | nil, d = tq.Day | nil}, {
  {ID = 1, AT = tq.value(tq.Time, "2025-12-31T23:30:00-01:00"), D = tq.value(tq.Day, "2026-12-31")},
  {ID = 2, AT = tq.value(tq.Time, "2026-01-01T00:30:00+01:00"), D = tq.value(tq.Day, "0001-01-01")},
  {ID = 3, AT = tq.value(tq.Time, "1970-01-01T00:00:00Z"), D = tq.value(tq.Day, "2024-02-29")},
  {ID = 4}})

local out = E:with_namespace(O)
out.identifier = e.id.key[1]
out.a = e.at:to_year():to_number()
out.d = e.d:to_year():to_number()
out.m = e.d:to_month():to_year():to_number()
out.s = e.at:to_year():to_number():to_string()
out.j = tq.tuple(e.d:to_year():to_number(), e.d:to_year())
return out
