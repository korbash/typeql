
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
local x0 = user.id.key[1]:inverse(deal.aid)
local x1 = bot.id.key[1]:inverse(x0:with_namespace(s).id.key[1])
local x2 = user.id.key[1]:inverse(x1:with_namespace(s).id.key[1])
local x3 = bot.id.key[1]:inverse(x2:with_namespace(s).id.key[1])
local x4 = user.id.key[1]:inverse(x3:with_namespace(s).id.key[1])
local x5 = bot.id.key[1]:inverse(x4:with_namespace(s).id.key[1])
local x6 = user.id.key[1]:inverse(x5:with_namespace(s).id.key[1])
local x7 = bot.id.key[1]:inverse(x6:with_namespace(s).id.key[1])
local x8 = user.id.key[1]:inverse(x7:with_namespace(s).id.key[1])
local x9 = bot.id.key[1]:inverse(x8:with_namespace(s).id.key[1])
local x10 = user.id.key[1]:inverse(x9:with_namespace(s).id.key[1])
local x11 = bot.id.key[1]:inverse(x10:with_namespace(s).id.key[1])
local x12 = user.id.key[1]:inverse(x11:with_namespace(s).id.key[1])
out.n = x12:with_namespace(s).name
out.t = tq.tuple(x12, x6:with_namespace(s).name)
return out
