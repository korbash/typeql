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

local I = deal.tag:image{"tag"}
I.sc = user.id:inverse(deal.aid):with_namespace(s).score:sum{by = deal.tag}
I.pw = bot.id:inverse(deal.aid):with_namespace(s).power:max{by = deal.tag}
I.nu = user.id:inverse(deal.aid):count{by = deal.tag}
return I
