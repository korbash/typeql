
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

local sv = svc.id.key[1]:inverse(deal.aid:to_string())
local out = Deal:with_namespace(O)
out.identifier = deal.id.key[1]
out.n = sv:with_namespace(s).name
out.c = Deal:count{by = sv}:at(sv)
return out
