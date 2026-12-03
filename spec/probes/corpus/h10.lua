local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
local out = Deal:with_namespace(O)
out.id = deal.id
out.x = Deal:count{by = tq.tuple(ref, deal.tag)}:at(tq.tuple(ref, deal.tag))
out.y = tq.tuple(ref, deal.tag):lag{order_by = deal.id}:is_not()
return out
