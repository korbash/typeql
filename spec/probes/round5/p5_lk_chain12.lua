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

local out = Deal:with_namespace(O)
out.id = deal.id
local x0 = user.id:inverse(deal.aid)
local x1 = bot.id:inverse(x0:with_namespace(s).id)
local x2 = user.id:inverse(x1:with_namespace(s).id)
local x3 = bot.id:inverse(x2:with_namespace(s).id)
local x4 = user.id:inverse(x3:with_namespace(s).id)
local x5 = bot.id:inverse(x4:with_namespace(s).id)
local x6 = user.id:inverse(x5:with_namespace(s).id)
local x7 = bot.id:inverse(x6:with_namespace(s).id)
local x8 = user.id:inverse(x7:with_namespace(s).id)
local x9 = bot.id:inverse(x8:with_namespace(s).id)
local x10 = user.id:inverse(x9:with_namespace(s).id)
local x11 = bot.id:inverse(x10:with_namespace(s).id)
local x12 = user.id:inverse(x11:with_namespace(s).id)
out.n = x12:with_namespace(s).name
out.t = tq.tuple(x12, x6:with_namespace(s).name)
return out
