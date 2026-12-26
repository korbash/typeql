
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
local u = user.id.key[1]:inverse(deal.aid)
out.c1 = Deal:count{by = u}:at(u)
out.c2 = Deal:count{by = user.id.key[1]:inverse(deal.aid)}:at(user.id.key[1]:inverse(deal.aid))
out.c3 = deal.amt:sum{by = user.id.key[1]:inverse(deal.aid)}:at(u)
return out
