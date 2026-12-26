
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = tq.use("probe_world").build(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
user.caption = user.score:gt(3)
bot.caption = bot.power
local label = ref:with_namespace(s).caption
local out = Deal:with_namespace(O)
out.identifier = deal.id.key[1]
out.r = label
out.t = tq.tuple(label, deal.id.key[1])
return out
