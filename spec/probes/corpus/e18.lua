local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
local out = Deal:with_namespace(O)
out.id = deal.id
out.u = user.id:inverse(deal.aid / 1)
out.u2 = user.id:inverse(deal.aid * 1.0):with_namespace(s).name
return out
