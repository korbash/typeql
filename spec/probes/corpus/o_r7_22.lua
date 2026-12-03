local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
local inner = Deal:case{{deal.day:is(9), deal.aid}}
local v = Deal:case{{deal.isu:is(true), inner}, {deal.isu:is(false), deal.tag}}
local I = v:image()
I.n = Deal:count{by = v}
local out = tq.Unit:with_namespace(O)
return I
