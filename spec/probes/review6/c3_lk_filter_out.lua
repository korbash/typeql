local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Deal, deal = W.User, W.user, W.Bot, W.bot, W.Deal, W.deal
local O = tq.file_namespace("output")
s.F = Deal:filter(user.id:inverse(deal.aid * 1):with_namespace(s).name:eq("u42"))
local out = s.F:with_namespace(O)
local L = user.id:inverse(deal.aid * 1):with_namespace(s).name
out.id = deal.id
out.c1 = s.F:case{{deal.isu, L}}
out.c2 = L
return out
