
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Deal, deal = W.User, W.user, W.Bot, W.bot, W.Deal, W.deal
local O = tq.file_namespace("output")
s.F = Deal:filter(user.id.key[1]:inverse(deal.aid * 1):with_namespace(s).name:eq("u42"))
local out = s.F:with_namespace(O)
local L = user.id.key[1]:inverse(deal.aid * 1):with_namespace(s).name
out.identifier = deal.id.key[1]
out.c1 = s.F:case{{deal.isu, L}}
out.c2 = L
return out
