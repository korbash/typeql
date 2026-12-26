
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
out.c001 = user.id.key[1]:inverse(deal.aid + 1):with_namespace(s).name
out.c002 = user.id.key[1]:inverse(deal.aid + 2):with_namespace(s).name
out.c003 = user.id.key[1]:inverse(deal.aid + 3):with_namespace(s).name
out.c004 = user.id.key[1]:inverse(deal.aid + 4):with_namespace(s).name
out.c005 = user.id.key[1]:inverse(deal.aid + 5):with_namespace(s).name
return out
