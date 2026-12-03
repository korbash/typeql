local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
User._value = Deal:count{by = user.id:inverse(deal.aid)}
local out = Deal:with_namespace(O)
out.id = deal.id
out.t = tq.tuple{u = user.id:inverse(deal.aid), i = deal.id}
return out
