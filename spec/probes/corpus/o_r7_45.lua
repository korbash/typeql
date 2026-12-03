local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
local nn = Deal:case{{deal.isu:is(true), Deal:case{{deal.day:is(99), deal.amt}}}, default = Deal:case{{deal.day:is(98), deal.amt}}}
local v = deal.isu:choose(nn, deal.amt / 2)
local I = v:image()
I.n = Deal:count{by = v}
return I
