local tq = require("typeql")
local s = tq.namespace("s")
local dwh = tq.namespace("dwh")
tq.use(s)
tq.set_default_namespace(s)
local W = require("world")(s, dwh)
local User, user, Bot, bot, Svc, svc, Deal, deal, ref = W.User, W.user, W.Bot, W.bot, W.Svc, W.svc, W.Deal, W.deal, W.ref
local O = tq.file_namespace("output")
local v = Deal:case{{deal.isu:is(true), deal.isu:choose(nil, nil)}, {deal.isu:is(false), deal.tag}, default = deal.amt}
local key = tq.tuple{v = v, d = deal.day}
local I = key:image()
I.n = Deal:count{by = key}
local out = Deal:with_namespace(O)
return I
