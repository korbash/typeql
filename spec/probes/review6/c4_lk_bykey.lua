local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Deal, deal = W.User, W.user, W.Bot, W.bot, W.Deal, W.deal
local O = tq.file_namespace("output")
local L = user.id:inverse(deal.aid * 1):with_namespace(s).name
local I = L:image{"name"}
I.a = deal.amt:sum{by = L}
I.b = deal.amt:sum{by = Deal:case{{deal.isu, L}}}
return I
