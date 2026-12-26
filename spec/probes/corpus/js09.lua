
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = tq.use("probe_w2").build(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

local out = Deal:with_namespace(O)
out.identifier = deal.id.key[1]
out.a = tq.tuple(tq.tuple{x = deal.id.key[1], y = deal.tag}, deal.amt)
out.b = tq.tuple{p = tq.tuple(deal.id.key[1], deal.tag), q = tq.tuple{r = deal.isu}}
out.c = tq.tuple(tq.tuple(deal.id.key[1], 1), tq.tuple(deal.tag, 2))
return out
