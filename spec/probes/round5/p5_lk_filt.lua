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

s.V = Deal:filter(deal.isu)
local vv = s.V:with_namespace(s)
local out = s.V:with_namespace(O)
out.id = vv.id
out.n = user.id:inverse(vv.aid):with_namespace(s).name
out.b = bot.id:inverse(vv.aid):with_namespace(s).name
out.t = tq.tuple(user.id:inverse(vv.aid), bot.id:inverse(vv.aid))
return out
