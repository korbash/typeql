local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local W2 = require("w2")(s, dwh)
local T, t = W2.T, W2.t
local O = tq.file_namespace("output")

User._value = user.name
Svc._value = svc.lvl
local r2 = deal.isu:choose(user.id:inverse(deal.aid), svc.id:inverse(deal.aid:to_string()))
local out = Deal:with_namespace(O)
out.id = deal.id
out.j = tq.tuple(r2, deal.id)
out.r = r2
return out
