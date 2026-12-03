local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Deal, deal = W.User, W.user, W.Bot, W.bot, W.Deal, W.deal
local O = tq.file_namespace("output")
local out = Deal:with_namespace(O)
out.id = deal.id
local L = user.id:inverse(deal.aid * 1):with_namespace(s).name
out.c1 = Deal:case{{deal.isu, Deal:case{{deal.amt:gt(15), L}}}}
out.c2 = Deal:case{{deal.amt:gt(15), L}}
out.c3 = L
return out
