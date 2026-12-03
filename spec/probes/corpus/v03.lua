local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
User._value = user.score:gt(3)
Bot._value = bot.power
local out = Deal:with_namespace(O)
out.id = deal.id
out.r = ref
out.t = tq.tuple(ref, deal.id)
return out
