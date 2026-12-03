local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
local L = deal.amt:lag{order_by = deal.id}
local out = Deal:with_namespace(O)
out.id = deal.id
out.t = deal.tag:top{by = L, limit = 2}
return out
