local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
User._value = user:case{{user.score:gt(2), user.score}, default = user.name}
local out = Deal:with_namespace(O)
out.id = deal.id
out.u = user.id:inverse(deal.aid)
out.t = tq.tuple(user.id:inverse(deal.aid), deal.tag)
return out
