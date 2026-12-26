
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

local t = tq.tuple(deal.tag, deal.amt)
local out = Deal:with_namespace(O)
out.identifier = deal.id.key[1]
out.e = t:eq(tq.tuple("a", 10))
out.c = Deal:count{by = t}:at(t)
out.m = deal.id.key[1]:max{by = t}:at(t)
return out
