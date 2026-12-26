
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")
local g = t:case{{t.ok, t.ds:to_date()}}

local out = T:with_namespace(O)
out.identifier = t.id.key[1]
out.t1 = tq.tuple(g, t.id.key[1])
out.t2 = tq.tuple(t.id.key[1], g)
out.t3 = tq.tuple{a = g, b = t.s}
out.t4 = tq.tuple(g, g:to_year())
out.t5 = tq.tuple(tq.tuple(g, 1), g)
return out
