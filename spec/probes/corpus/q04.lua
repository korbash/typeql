local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
local mapping = deal.amt:max{by = deal.day}
local out = Deal:with_namespace(O)
out.id = deal.id
out.a = mapping:asof(deal.day)
out.t = tq.tuple(deal.day, mapping:asof(deal.day, {fallback = "next"}))
return out
