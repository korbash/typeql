local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
local k = tq.tuple(deal.tag, deal.amt)
local out = tq.Unit:with_namespace(O)
out.u = k:uniq()
out.mn = deal.amt:min{by = k}:max()
return out
