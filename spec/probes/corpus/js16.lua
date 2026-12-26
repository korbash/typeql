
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
  {ID = 1, AT = tq.value(tq.Time, "2026-01-01T10:00:00Z"), D = tq.value(tq.Day, "2026-03-04")},
  {ID = 2}})
local out = E:with_namespace(O)
out.identifier = e.id.key[1]
out.j = tq.tuple(e.d, e.d:to_month(), e.d:to_year())
out.k = tq.tuple{d = e.d, w = e.d:to_week(), q = e.d:to_quarter()}
return out
